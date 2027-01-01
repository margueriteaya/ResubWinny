#include "arib_caption_bridge.h"

#include <algorithm>
#include <cstring>
#include <memory>
#include <string>
#include <vector>

#include <aribcaption/aribcaption.hpp>

struct acb_decoder {
    aribcaption::Context context;
    std::unique_ptr<aribcaption::Decoder> decoder;
    std::unique_ptr<aribcaption::Renderer> renderer;
    acb_rendered_image rendered = {};
    std::vector<uint8_t> rendered_pixels;
};

struct acb_drcs_data {
    acb_drcs_glyph glyph = {};
    std::vector<uint8_t> pixels;
};

struct acb_caption_event {
    std::vector<acb_region> regions;
    std::vector<acb_character> characters;
    std::vector<acb_drcs_data> drcs;
};

namespace {

void reset_feed_error(acb_decoder* handle, acb_caption_summary* summary,
                      acb_caption_event** event) noexcept {
    if (handle) {
        handle->rendered = {};
        handle->rendered_pixels.clear();
    }
    if (summary) *summary = {};
    if (event) *event = nullptr;
}

}  // namespace

static void copy_string(char* destination, size_t capacity, const char* source) {
    if (!destination || capacity == 0) return;
    std::memset(destination, 0, capacity);
    if (source) {
        const size_t length = std::min(std::strlen(source), capacity - 1);
        if (length > 0) {
            std::memcpy(destination, source, length);
        }
    }
}

static void copy_drcs(acb_caption_event* event, const aribcaption::Caption& caption, uint32_t code) {
    if (!event) return;
    for (const auto& existing : event->drcs) {
        if (existing.glyph.drcs_code == code) return;
    }
    const auto it = caption.drcs_map.find(code);
    if (it == caption.drcs_map.end()) return;
    const auto& source = it->second;
    acb_drcs_data target;
    target.glyph.drcs_code = code;
    target.glyph.width = source.width;
    target.glyph.height = source.height;
    target.glyph.depth = source.depth;
    target.glyph.depth_bits = source.depth_bits;
    target.glyph.alternative_codepoint = source.alternative_ucs4;
    copy_string(target.glyph.md5, sizeof(target.glyph.md5), source.md5.c_str());
    copy_string(target.glyph.alternative_text, sizeof(target.glyph.alternative_text),
                source.alternative_text.c_str());
    target.pixels = source.pixels;
    target.glyph.pixel_count = target.pixels.size();
    event->drcs.push_back(std::move(target));
}

acb_decoder* acb_decoder_create(void) {
    try {
        auto handle = std::make_unique<acb_decoder>();
        handle->decoder = std::make_unique<aribcaption::Decoder>(handle->context);
        handle->renderer = std::make_unique<aribcaption::Renderer>(handle->context);
        if (!handle->decoder->Initialize(
                aribcaption::EncodingScheme::kARIB_STD_B24_JIS,
                aribcaption::CaptionType::kCaption,
                aribcaption::Profile::kProfileA,
                aribcaption::LanguageId::kFirst) ||
            !handle->renderer->Initialize(
                aribcaption::CaptionType::kCaption,
                aribcaption::FontProviderType::kAuto,
                aribcaption::TextRendererType::kAuto)) {
            return nullptr;
        }
        handle->renderer->SetMergeRegionImages(true);
        handle->renderer->SetStrokeWidth(2.0f);
        handle->renderer->SetReplaceDRCS(false);
        handle->renderer->SetForceNoRuby(false);
        handle->renderer->SetForceNoBackground(false);
        const std::vector<std::string> fonts = {"Rounded M+ 1m for ARIB", "sans-serif"};
        handle->renderer->SetDefaultFontFamily(fonts, true);
        return handle.release();
    } catch (...) {
        return nullptr;
    }
}

void acb_decoder_destroy(acb_decoder* handle) {
    try {
        delete handle;
    } catch (...) {
    }
}

int acb_decoder_feed(acb_decoder* handle, const uint8_t* data, size_t size,
                     int64_t pts_ms, acb_caption_summary* summary,
                     acb_caption_event** event) {
    if (summary) *summary = {};
    if (event) *event = nullptr;
    if (!handle || !handle->decoder || !handle->renderer || !data || size == 0 || !summary) {
        return 0;
    }

    try {
        aribcaption::DecodeResult decode_result;
        const auto status = handle->decoder->Decode(data, size, pts_ms, decode_result);
        summary->status = static_cast<int>(status);
        if (status != aribcaption::DecodeStatus::kGotCaption) return summary->status;
        if (!decode_result.caption) {
            reset_feed_error(handle, summary, event);
            return 0;
        }

        const auto& caption = *decode_result.caption;
        summary->pts_ms = caption.pts;
        summary->wait_duration_ms = caption.wait_duration;
        summary->plane_width = caption.plane_width;
        summary->plane_height = caption.plane_height;
        summary->region_count = static_cast<uint32_t>(caption.regions.size());
        handle->rendered = {};
        handle->rendered_pixels.clear();
        handle->renderer->SetFrameSize(caption.plane_width, caption.plane_height);
        // Pass const Caption& so libaribcaption copies rather than invoking Caption(Caption&&) noexcept.
        handle->renderer->AppendCaption(caption);
        {
            aribcaption::RenderResult render_result;
            if (handle->renderer->Render(caption.pts, render_result) ==
                    aribcaption::RenderStatus::kGotImage &&
                !render_result.images.empty() && !render_result.images[0].bitmap.empty()) {
                const auto& image = render_result.images[0];
                handle->rendered_pixels.assign(image.bitmap.begin(), image.bitmap.end());
                handle->rendered = {
                    image.width, image.height, image.stride,
                    image.dst_x, image.dst_y, image.bitmap.size()
                };
            }
        }
        std::unique_ptr<acb_caption_event> captured =
            event ? std::make_unique<acb_caption_event>() : nullptr;
        for (const auto& region : caption.regions) {
            const auto char_count = static_cast<uint32_t>(region.chars.size());
            if (captured) {
                captured->regions.push_back({
                    region.x, region.y, region.width, region.height,
                    static_cast<uint8_t>(region.is_ruby),
                    static_cast<uint32_t>(captured->characters.size()), char_count,
                });
            }
            summary->character_count += char_count;
            for (const auto& source : region.chars) {
                if (source.type == aribcaption::CaptionCharType::kDRCS) {
                    summary->unresolved_drcs_count++;
                }
                if (captured) {
                    acb_character target = {};
                    target.type = static_cast<uint32_t>(source.type);
                    target.codepoint = source.codepoint;
                    target.pua_codepoint = source.pua_codepoint;
                    target.source_graphic_set = source.source_graphic_set;
                    target.source_ku = source.source_ku;
                    target.source_ten = source.source_ten;
                    target.drcs_code = source.drcs_code;
                    target.x = source.x;
                    target.y = source.y;
                    target.width = source.char_width;
                    target.height = source.char_height;
                    target.horizontal_spacing = source.char_horizontal_spacing;
                    target.vertical_spacing = source.char_vertical_spacing;
                    target.horizontal_scale = source.char_horizontal_scale;
                    target.vertical_scale = source.char_vertical_scale;
                    target.text_color = source.text_color.u32;
                    target.back_color = source.back_color.u32;
                    target.stroke_color = source.stroke_color.u32;
                    target.style = static_cast<uint32_t>(source.style);
                    target.enclosure_style = static_cast<uint32_t>(source.enclosure_style);
                    std::memcpy(target.utf8, source.u8str, sizeof(target.utf8));
                    captured->characters.push_back(target);
                    if (source.type == aribcaption::CaptionCharType::kDRCS ||
                        source.type == aribcaption::CaptionCharType::kDRCSReplaced) {
                        copy_drcs(captured.get(), caption, source.drcs_code);
                    }
                }
            }
        }
        if (event) *event = captured.release();
        return summary->status;
    } catch (...) {
        reset_feed_error(handle, summary, event);
        return 0;
    }
}

int acb_decoder_get_rendered_image(const acb_decoder* handle, acb_rendered_image* image) {
    try {
        if (!handle || !image || handle->rendered_pixels.empty()) return 0;
        *image = handle->rendered;
        return 1;
    } catch (...) {
        return 0;
    }
}

size_t acb_decoder_copy_rendered_rgba(const acb_decoder* handle, uint8_t* destination, size_t capacity) {
    try {
        if (!handle) return 0;
        if (destination && capacity >= handle->rendered_pixels.size() && !handle->rendered_pixels.empty()) {
            std::memcpy(destination, handle->rendered_pixels.data(), handle->rendered_pixels.size());
        }
        return handle->rendered_pixels.size();
    } catch (...) {
        return 0;
    }
}

void acb_caption_event_destroy(acb_caption_event* event) {
    try {
        delete event;
    } catch (...) {
    }
}

uint32_t acb_caption_event_region_count(const acb_caption_event* event) {
    try {
        return event ? static_cast<uint32_t>(event->regions.size()) : 0;
    } catch (...) {
        return 0;
    }
}

int acb_caption_event_region_at(const acb_caption_event* event, uint32_t index, acb_region* region) {
    try {
        if (!event || !region || index >= event->regions.size()) return 0;
        *region = event->regions[index];
        return 1;
    } catch (...) {
        return 0;
    }
}

uint32_t acb_caption_event_character_count(const acb_caption_event* event) {
    try {
        return event ? static_cast<uint32_t>(event->characters.size()) : 0;
    } catch (...) {
        return 0;
    }
}

int acb_caption_event_character_at(const acb_caption_event* event, uint32_t index,
                                   acb_character* character) {
    try {
        if (!event || !character || index >= event->characters.size()) return 0;
        *character = event->characters[index];
        return 1;
    } catch (...) {
        return 0;
    }
}

uint32_t acb_caption_event_drcs_count(const acb_caption_event* event) {
    try {
        return event ? static_cast<uint32_t>(event->drcs.size()) : 0;
    } catch (...) {
        return 0;
    }
}

int acb_caption_event_drcs_at(const acb_caption_event* event, uint32_t index,
                               acb_drcs_glyph* glyph) {
    try {
        if (!event || !glyph || index >= event->drcs.size()) return 0;
        *glyph = event->drcs[index].glyph;
        return 1;
    } catch (...) {
        return 0;
    }
}

size_t acb_caption_event_copy_drcs_pixels(const acb_caption_event* event, uint32_t index,
                                          uint8_t* destination, size_t capacity) {
    try {
        if (!event || index >= event->drcs.size()) return 0;
        const auto& pixels = event->drcs[index].pixels;
        if (destination && capacity >= pixels.size() && !pixels.empty()) {
            std::memcpy(destination, pixels.data(), pixels.size());
        }
        return pixels.size();
    } catch (...) {
        return 0;
    }
}
