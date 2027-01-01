#include "resub_aribtlv_bridge.h"

#include <aribtlv/aribtlv.h>

#include <cstdio>
#include <exception>
#include <new>
#include <vector>

static_assert(ARIBTLV_C_API_VERSION == 6,
              "review the bridge before updating libaribtlv's C API");

struct resub_aribtlv_demuxer {
    aribtlv_demuxer *inner = nullptr;
    resub_aribtlv_callbacks callbacks{};
    void *opaque = nullptr;
    int callback_error_code = ARIBTLV_OK;
    char callback_error_message[256]{};
};

namespace {

void clear_callback_error(resub_aribtlv_demuxer *state) noexcept {
    if (!state) {
        return;
    }
    state->callback_error_code = ARIBTLV_OK;
    state->callback_error_message[0] = '\0';
}

void record_callback_error(resub_aribtlv_demuxer *state,
                           int code,
                           const char *message) noexcept {
    if (!state || state->callback_error_code != ARIBTLV_OK) {
        return;
    }
    state->callback_error_code = code;
    const char *text =
        (message && message[0] != '\0') ? message : "internal bridge error";
    std::snprintf(state->callback_error_message,
                  sizeof(state->callback_error_message), "%s", text);
}

void notify_callback_error(resub_aribtlv_demuxer *state,
                           int code,
                           uint64_t input_offset,
                           const char *message) noexcept {
    record_callback_error(state, code, message);
    if (!state || !state->callbacks.on_error) {
        return;
    }
    const resub_aribtlv_error event{
        static_cast<int32_t>(code),
        input_offset,
        0,
        state->callback_error_message,
    };
    try {
        state->callbacks.on_error(state->opaque, &event);
    } catch (...) {
    }
}

void on_track(void *opaque, const aribtlv_track_info *track) {
    auto *state = static_cast<resub_aribtlv_demuxer *>(opaque);
    try {
        if (!state || !track || track->kind != ARIBTLV_TRACK_SUBTITLE ||
            track->codec != ARIBTLV_CODEC_TTML || !track->subtitle ||
            !state->callbacks.on_track) {
            return;
        }
        const auto &source = *track->subtitle;
        const resub_aribtlv_subtitle_track event{
            track->track_id,
            track->context_id,
            track->packet_id,
            track->component_tag,
            source.tag,
            source.info_version,
            source.type,
            source.format,
            source.operation_mode,
            source.timing_mode,
            source.display_mode,
            source.resolution,
            source.compression_type,
            source.has_start_mpu_sequence_number,
            source.start_mpu_sequence_number,
            source.has_reference_start_ntp,
            source.reference_start_ntp,
            source.reference_start_time_leap_indicator,
            track->language,
        };
        state->callbacks.on_track(state->opaque, &event);
    } catch (const std::bad_alloc &) {
        notify_callback_error(state, ARIBTLV_ERROR_OUT_OF_MEMORY, 0,
                              "out of memory in aribtlv on_track callback");
    } catch (const std::exception &error) {
        notify_callback_error(state, ARIBTLV_ERROR_INTERNAL, 0, error.what());
    } catch (...) {
        notify_callback_error(
            state, ARIBTLV_ERROR_INTERNAL, 0,
            "unknown C++ exception in aribtlv on_track callback");
    }
}

void on_access_unit(void *opaque, const aribtlv_access_unit *unit) {
    auto *state = static_cast<resub_aribtlv_demuxer *>(opaque);
    try {
        if (!state || !unit || unit->codec != ARIBTLV_CODEC_TTML ||
            !state->callbacks.on_caption) {
            return;
        }
        if (unit->subtitle_resource_count > 0 && !unit->subtitle_resources) {
            notify_callback_error(state, ARIBTLV_ERROR_INTERNAL,
                                  unit->input_offset,
                                  "invalid subtitle resource pointer");
            return;
        }
        std::vector<resub_aribtlv_subtitle_resource> resources;
        resources.reserve(unit->subtitle_resource_count);
        for (size_t index = 0; index < unit->subtitle_resource_count; ++index) {
            const auto &resource = unit->subtitle_resources[index];
            resources.push_back({resource.subsample_number, resource.data_type,
                                 resource.data, resource.size});
        }
        const resub_aribtlv_caption_unit event{
            unit->track_id,
            unit->component_tag,
            unit->data,
            unit->size,
            unit->pts.value,
            unit->pts.timescale,
            unit->input_offset,
            unit->random_access,
            unit->discontinuity,
            unit->discontinuity_reasons,
            unit->has_subtitle_timing_mode,
            unit->subtitle_timing_mode,
            unit->has_subtitle_operation_mode,
            unit->subtitle_operation_mode,
            unit->has_subtitle_display_mode,
            unit->subtitle_display_mode,
            unit->has_subtitle_compression_type,
            unit->subtitle_compression_type,
            unit->has_mpu_sequence_number,
            unit->mpu_sequence_number,
            unit->has_subtitle_reference_start_pts,
            unit->subtitle_reference_start_pts.value,
            unit->subtitle_reference_start_pts.timescale,
            resources.empty() ? nullptr : resources.data(),
            resources.size(),
        };
        state->callbacks.on_caption(state->opaque, &event);
    } catch (const std::bad_alloc &) {
        notify_callback_error(
            state, ARIBTLV_ERROR_OUT_OF_MEMORY, unit ? unit->input_offset : 0,
            "out of memory in aribtlv on_access_unit callback");
    } catch (const std::exception &error) {
        notify_callback_error(state, ARIBTLV_ERROR_INTERNAL,
                              unit ? unit->input_offset : 0, error.what());
    } catch (...) {
        notify_callback_error(
            state, ARIBTLV_ERROR_INTERNAL, unit ? unit->input_offset : 0,
            "unknown C++ exception in aribtlv on_access_unit callback");
    }
}

void on_error(void *opaque, const aribtlv_error *error) {
    auto *state = static_cast<resub_aribtlv_demuxer *>(opaque);
    try {
        if (!state || !error || !state->callbacks.on_error) {
            return;
        }
        const resub_aribtlv_error event{static_cast<int32_t>(error->code),
                                        error->input_offset, error->recoverable,
                                        error->message};
        state->callbacks.on_error(state->opaque, &event);
    } catch (const std::bad_alloc &) {
        record_callback_error(state, ARIBTLV_ERROR_OUT_OF_MEMORY,
                              "out of memory in aribtlv on_error callback");
    } catch (const std::exception &err) {
        record_callback_error(state, ARIBTLV_ERROR_INTERNAL, err.what());
    } catch (...) {
        record_callback_error(
            state, ARIBTLV_ERROR_INTERNAL,
            "unknown C++ exception in aribtlv on_error callback");
    }
}

}  // namespace

extern "C" uint32_t resub_aribtlv_bridge_abi_version(void) {
    try {
        return RESUB_ARIBTLV_BRIDGE_ABI_VERSION;
    } catch (...) {
        return 0;
    }
}

extern "C" resub_aribtlv_demuxer *resub_aribtlv_create(
    const resub_aribtlv_callbacks *callbacks, void *opaque) {
    resub_aribtlv_demuxer *state = nullptr;
    try {
        if (!callbacks || callbacks->struct_size != sizeof(*callbacks)) {
            return nullptr;
        }
        state = new (std::nothrow) resub_aribtlv_demuxer{};
        if (!state) {
            return nullptr;
        }
        state->callbacks = *callbacks;
        state->opaque = opaque;
        aribtlv_callbacks upstream{};
        aribtlv_callbacks_init(&upstream);
        upstream.on_track = on_track;
        upstream.on_access_unit = on_access_unit;
        upstream.on_error = on_error;
        aribtlv_config config{};
        aribtlv_config_init(&config);
        config.collect_application_resources = 0;
        state->inner = aribtlv_demuxer_create(&config, &upstream, state);
        if (!state->inner ||
            aribtlv_demuxer_set_subtitle_passthrough(state->inner, 1) != ARIBTLV_OK) {
            if (state->inner) {
                aribtlv_demuxer_destroy(state->inner);
            }
            delete state;
            return nullptr;
        }
        return state;
    } catch (...) {
        if (state) {
            if (state->inner) {
                try {
                    aribtlv_demuxer_destroy(state->inner);
                } catch (...) {
                }
            }
            delete state;
        }
        return nullptr;
    }
}

extern "C" void resub_aribtlv_destroy(resub_aribtlv_demuxer *demuxer) {
    try {
        if (!demuxer) {
            return;
        }
        if (demuxer->inner) {
            aribtlv_demuxer_destroy(demuxer->inner);
        }
        delete demuxer;
    } catch (...) {
    }
}

extern "C" int resub_aribtlv_push(resub_aribtlv_demuxer *demuxer,
                                   const uint8_t *data, size_t size) {
    if (!demuxer || !demuxer->inner) {
        return ARIBTLV_ERROR_INVALID_ARGUMENT;
    }
    try {
        clear_callback_error(demuxer);
        if (!data && size != 0) {
            return ARIBTLV_ERROR_INVALID_ARGUMENT;
        }
        const int result = aribtlv_demuxer_push(demuxer->inner, data, size);
        if (demuxer->callback_error_code != ARIBTLV_OK) {
            return demuxer->callback_error_code;
        }
        return result;
    } catch (const std::bad_alloc &) {
        record_callback_error(demuxer, ARIBTLV_ERROR_OUT_OF_MEMORY,
                              "out of memory in resub_aribtlv_push");
        return ARIBTLV_ERROR_OUT_OF_MEMORY;
    } catch (const std::exception &error) {
        record_callback_error(demuxer, ARIBTLV_ERROR_INTERNAL, error.what());
        return ARIBTLV_ERROR_INTERNAL;
    } catch (...) {
        record_callback_error(demuxer, ARIBTLV_ERROR_INTERNAL,
                              "unknown C++ exception in resub_aribtlv_push");
        return ARIBTLV_ERROR_INTERNAL;
    }
}

extern "C" int resub_aribtlv_flush(resub_aribtlv_demuxer *demuxer) {
    if (!demuxer || !demuxer->inner) {
        return ARIBTLV_ERROR_INVALID_ARGUMENT;
    }
    try {
        clear_callback_error(demuxer);
        const int result = aribtlv_demuxer_flush(demuxer->inner);
        if (demuxer->callback_error_code != ARIBTLV_OK) {
            return demuxer->callback_error_code;
        }
        return result;
    } catch (const std::bad_alloc &) {
        record_callback_error(demuxer, ARIBTLV_ERROR_OUT_OF_MEMORY,
                              "out of memory in resub_aribtlv_flush");
        return ARIBTLV_ERROR_OUT_OF_MEMORY;
    } catch (const std::exception &error) {
        record_callback_error(demuxer, ARIBTLV_ERROR_INTERNAL, error.what());
        return ARIBTLV_ERROR_INTERNAL;
    } catch (...) {
        record_callback_error(demuxer, ARIBTLV_ERROR_INTERNAL,
                              "unknown C++ exception in resub_aribtlv_flush");
        return ARIBTLV_ERROR_INTERNAL;
    }
}

extern "C" const char *resub_aribtlv_last_error(
    const resub_aribtlv_demuxer *demuxer) {
    try {
        if (!demuxer || !demuxer->inner) {
            return "invalid libaribtlv demuxer";
        }
        if (demuxer->callback_error_code != ARIBTLV_OK &&
            demuxer->callback_error_message[0] != '\0') {
            return demuxer->callback_error_message;
        }
        const char *message = aribtlv_demuxer_last_error(demuxer->inner);
        return message ? message : "";
    } catch (...) {
        return "internal bridge error";
    }
}
