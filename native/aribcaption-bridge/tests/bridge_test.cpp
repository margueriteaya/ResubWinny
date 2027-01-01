#include "arib_caption_bridge.h"
#include "sample_data.h"

#include <cstddef>
#include <cstdint>
#include <cstdlib>
#include <cstring>
#include <iostream>
#include <new>
#include <vector>

#ifdef _WIN32
#include <malloc.h>
#endif

namespace {

thread_local bool g_oom_armed = false;
thread_local std::size_t g_oom_countdown = 0;
thread_local bool g_oom_triggered = false;

bool should_fail_alloc() noexcept {
    if (!g_oom_armed) {
        return false;
    }
    if (g_oom_countdown == 0) {
        g_oom_triggered = true;
        g_oom_armed = false;
        return true;
    }
    --g_oom_countdown;
    return false;
}

void* raw_alloc(std::size_t size) noexcept {
    return std::malloc(size == 0 ? 1 : size);
}

void raw_free(void* ptr) noexcept {
    std::free(ptr);
}

void* raw_aligned_alloc(std::size_t size, std::align_val_t align) noexcept {
    const std::size_t alignment = static_cast<std::size_t>(align);
    const std::size_t alloc_size = size == 0 ? 1 : size;
#ifdef _WIN32
    return _aligned_malloc(alloc_size, alignment);
#else
    if (alignment <= alignof(std::max_align_t)) {
        return std::malloc(alloc_size);
    }
    void* ptr = nullptr;
    if (posix_memalign(&ptr, alignment, alloc_size) != 0) {
        return nullptr;
    }
    return ptr;
#endif
}

void raw_aligned_free(void* ptr) noexcept {
#ifdef _WIN32
    _aligned_free(ptr);
#else
    std::free(ptr);
#endif
}

struct ScopedFailOnAlloc {
    explicit ScopedFailOnAlloc(std::size_t fail_index) noexcept {
        g_oom_countdown = fail_index;
        g_oom_triggered = false;
        g_oom_armed = true;
    }
    ~ScopedFailOnAlloc() {
        g_oom_armed = false;
    }
    bool triggered() const noexcept {
        return g_oom_triggered;
    }
};

}  // namespace

void* operator new(std::size_t size) {
    if (should_fail_alloc()) {
        throw std::bad_alloc();
    }
    if (void* ptr = raw_alloc(size)) {
        return ptr;
    }
    throw std::bad_alloc();
}

void* operator new[](std::size_t size) {
    return ::operator new(size);
}

void* operator new(std::size_t size, const std::nothrow_t&) noexcept {
    if (should_fail_alloc()) {
        return nullptr;
    }
    return raw_alloc(size);
}

void* operator new[](std::size_t size, const std::nothrow_t& tag) noexcept {
    return ::operator new(size, tag);
}

void* operator new(std::size_t size, std::align_val_t align) {
    if (should_fail_alloc()) {
        throw std::bad_alloc();
    }
    if (void* ptr = raw_aligned_alloc(size, align)) {
        return ptr;
    }
    throw std::bad_alloc();
}

void* operator new[](std::size_t size, std::align_val_t align) {
    return ::operator new(size, align);
}

void* operator new(std::size_t size, std::align_val_t align, const std::nothrow_t&) noexcept {
    if (should_fail_alloc()) {
        return nullptr;
    }
    return raw_aligned_alloc(size, align);
}

void* operator new[](std::size_t size, std::align_val_t align, const std::nothrow_t& tag) noexcept {
    return ::operator new(size, align, tag);
}

void operator delete(void* ptr) noexcept {
    raw_free(ptr);
}

void operator delete[](void* ptr) noexcept {
    raw_free(ptr);
}

void operator delete(void* ptr, std::size_t) noexcept {
    raw_free(ptr);
}

void operator delete[](void* ptr, std::size_t) noexcept {
    raw_free(ptr);
}

void operator delete(void* ptr, const std::nothrow_t&) noexcept {
    raw_free(ptr);
}

void operator delete[](void* ptr, const std::nothrow_t&) noexcept {
    raw_free(ptr);
}

void operator delete(void* ptr, std::align_val_t) noexcept {
    raw_aligned_free(ptr);
}

void operator delete[](void* ptr, std::align_val_t) noexcept {
    raw_aligned_free(ptr);
}

void operator delete(void* ptr, std::size_t, std::align_val_t) noexcept {
    raw_aligned_free(ptr);
}

void operator delete[](void* ptr, std::size_t, std::align_val_t) noexcept {
    raw_aligned_free(ptr);
}

void operator delete(void* ptr, std::align_val_t, const std::nothrow_t&) noexcept {
    raw_aligned_free(ptr);
}

void operator delete[](void* ptr, std::align_val_t, const std::nothrow_t&) noexcept {
    raw_aligned_free(ptr);
}

namespace {

int g_failures = 0;

void check(bool condition, const char* expr, int line) {
    if (!condition) {
        std::cerr << "FAIL line " << line << ": " << expr << '\n';
        ++g_failures;
    }
}

#define CHECK(cond) check((cond), #cond, __LINE__)

acb_caption_summary poisoned_summary() {
    acb_caption_summary summary{};
    summary.status = 99;
    summary.pts_ms = 12345;
    summary.wait_duration_ms = 6789;
    summary.plane_width = 960;
    summary.plane_height = 540;
    summary.region_count = 77;
    summary.character_count = 88;
    summary.unresolved_drcs_count = 99;
    return summary;
}

void assert_summary_zeroed(const acb_caption_summary& summary) {
    CHECK(summary.status == 0);
    CHECK(summary.pts_ms == 0);
    CHECK(summary.wait_duration_ms == 0);
    CHECK(summary.plane_width == 0);
    CHECK(summary.plane_height == 0);
    CHECK(summary.region_count == 0);
    CHECK(summary.character_count == 0);
    CHECK(summary.unresolved_drcs_count == 0);
}

void test_null_and_bounds_all_entry_points() {
    acb_decoder_destroy(nullptr);
    acb_caption_event_destroy(nullptr);

    acb_caption_summary summary = poisoned_summary();
    acb_caption_event* event = reinterpret_cast<acb_caption_event*>(0x1);
    CHECK(acb_decoder_feed(nullptr, sample_data_1, sizeof(sample_data_1), 0, &summary, &event) == 0);
    assert_summary_zeroed(summary);
    CHECK(event == nullptr);

    acb_decoder* decoder = acb_decoder_create();
    CHECK(decoder != nullptr);
    if (!decoder) {
        return;
    }

    summary = poisoned_summary();
    event = reinterpret_cast<acb_caption_event*>(0x1);
    CHECK(acb_decoder_feed(decoder, nullptr, sizeof(sample_data_1), 0, &summary, &event) == 0);
    assert_summary_zeroed(summary);
    CHECK(event == nullptr);

    summary = poisoned_summary();
    event = reinterpret_cast<acb_caption_event*>(0x1);
    CHECK(acb_decoder_feed(decoder, sample_data_1, 0, 0, &summary, &event) == 0);
    assert_summary_zeroed(summary);
    CHECK(event == nullptr);

    event = reinterpret_cast<acb_caption_event*>(0x1);
    CHECK(acb_decoder_feed(decoder, sample_data_1, sizeof(sample_data_1), 0, nullptr, &event) == 0);
    CHECK(event == nullptr);

    acb_rendered_image image{};
    CHECK(acb_decoder_get_rendered_image(nullptr, &image) == 0);
    CHECK(acb_decoder_get_rendered_image(decoder, nullptr) == 0);
    CHECK(acb_decoder_get_rendered_image(decoder, &image) == 0);

    uint8_t buffer[16] = {};
    CHECK(acb_decoder_copy_rendered_rgba(nullptr, buffer, sizeof(buffer)) == 0);
    CHECK(acb_decoder_copy_rendered_rgba(decoder, buffer, sizeof(buffer)) == 0);

    CHECK(acb_caption_event_region_count(nullptr) == 0);
    acb_region region{};
    CHECK(acb_caption_event_region_at(nullptr, 0, &region) == 0);

    CHECK(acb_caption_event_character_count(nullptr) == 0);
    acb_character character{};
    CHECK(acb_caption_event_character_at(nullptr, 0, &character) == 0);

    CHECK(acb_caption_event_drcs_count(nullptr) == 0);
    acb_drcs_glyph glyph{};
    CHECK(acb_caption_event_drcs_at(nullptr, 0, &glyph) == 0);
    CHECK(acb_caption_event_copy_drcs_pixels(nullptr, 0, buffer, sizeof(buffer)) == 0);

    // Populate a DRCS event to test out-of-bounds and null out-pointer accessors.
    summary = {};
    event = nullptr;
    CHECK(acb_decoder_feed(decoder, sample_data_drcs_1, sizeof(sample_data_drcs_1), 100, &summary,
                           &event) == 2);
    CHECK(event != nullptr);
    if (event) {
        const uint32_t rcount = acb_caption_event_region_count(event);
        const uint32_t ccount = acb_caption_event_character_count(event);
        const uint32_t dcount = acb_caption_event_drcs_count(event);
        CHECK(rcount > 0);
        CHECK(ccount > 0);
        CHECK(dcount > 0);

        CHECK(acb_caption_event_region_at(event, rcount, &region) == 0);
        CHECK(acb_caption_event_region_at(event, 0, nullptr) == 0);
        CHECK(acb_caption_event_character_at(event, ccount, &character) == 0);
        CHECK(acb_caption_event_character_at(event, 0, nullptr) == 0);
        CHECK(acb_caption_event_drcs_at(event, dcount, &glyph) == 0);
        CHECK(acb_caption_event_drcs_at(event, 0, nullptr) == 0);
        CHECK(acb_caption_event_copy_drcs_pixels(event, dcount, buffer, sizeof(buffer)) == 0);

        CHECK(acb_caption_event_drcs_at(event, 0, &glyph) == 1);
        CHECK(glyph.pixel_count > 0);
        CHECK(acb_caption_event_copy_drcs_pixels(event, 0, nullptr, 0) == glyph.pixel_count);
        CHECK(acb_caption_event_copy_drcs_pixels(event, 0, buffer, 1) == glyph.pixel_count);

        acb_caption_event_destroy(event);
    }

    acb_decoder_destroy(decoder);
}

void test_normal_decode_and_invalid_payload() {
    acb_decoder* decoder = acb_decoder_create();
    CHECK(decoder != nullptr);
    if (!decoder) {
        return;
    }

    // 1. Standard B24 sample_data_1
    acb_caption_summary summary{};
    acb_caption_event* event = nullptr;
    CHECK(acb_decoder_feed(decoder, sample_data_1, sizeof(sample_data_1), 500, &summary, &event) == 2);
    CHECK(summary.status == 2);
    CHECK(summary.pts_ms == 500);
    CHECK(summary.region_count > 0);
    CHECK(summary.character_count > 0);
    CHECK(event != nullptr);
    if (event) {
        CHECK(acb_caption_event_region_count(event) == summary.region_count);
        CHECK(acb_caption_event_character_count(event) == summary.character_count);
        acb_region region{};
        CHECK(acb_caption_event_region_at(event, 0, &region) == 1);
        acb_character character{};
        CHECK(acb_caption_event_character_at(event, 0, &character) == 1);
        acb_caption_event_destroy(event);
    }

    acb_rendered_image image{};
    CHECK(acb_decoder_get_rendered_image(decoder, &image) == 1);
    CHECK(image.width > 0);
    CHECK(image.height > 0);
    CHECK(image.bitmap_size > 0);
    std::vector<uint8_t> rgba(image.bitmap_size);
    CHECK(acb_decoder_copy_rendered_rgba(decoder, rgba.data(), rgba.size()) == image.bitmap_size);

    // 2. DRCS sample_data_drcs_1
    summary = {};
    event = nullptr;
    CHECK(acb_decoder_feed(decoder, sample_data_drcs_1, sizeof(sample_data_drcs_1), 1000, &summary,
                           &event) == 2);
    CHECK(summary.status == 2);
    CHECK(event != nullptr);
    if (event) {
        const uint32_t drcs_count = acb_caption_event_drcs_count(event);
        CHECK(drcs_count > 0);
        acb_drcs_glyph glyph{};
        CHECK(acb_caption_event_drcs_at(event, 0, &glyph) == 1);
        CHECK(glyph.width > 0 && glyph.height > 0);
        CHECK(glyph.pixel_count > 0);
        std::vector<uint8_t> pixels(glyph.pixel_count);
        CHECK(acb_caption_event_copy_drcs_pixels(event, 0, pixels.data(), pixels.size()) ==
              glyph.pixel_count);
        acb_caption_event_destroy(event);
    }

    // 3. Invalid payload rejection
    const uint8_t invalid_payload[] = {0x80, 0xff, 0x00};
    summary = {};
    event = reinterpret_cast<acb_caption_event*>(0x1);
    CHECK(acb_decoder_feed(decoder, invalid_payload, sizeof(invalid_payload), 0, &summary,
                           &event) == 0);
    CHECK(summary.status == 0);
    CHECK(event == nullptr);

    acb_decoder_destroy(decoder);
}

void test_bad_alloc_sweep_create() {
    constexpr std::size_t kMaxSweep = 512;
    bool completed = false;
    for (std::size_t fail_idx = 0; fail_idx < kMaxSweep; ++fail_idx) {
        acb_decoder* decoder = nullptr;
        bool triggered = false;
        bool escaped = false;
        try {
            ScopedFailOnAlloc oom(fail_idx);
            decoder = acb_decoder_create();
            triggered = oom.triggered();
        } catch (...) {
            escaped = true;
        }
        CHECK(!escaped);
        if (decoder) {
            acb_decoder_destroy(decoder);
        }
        if (!triggered) {
            CHECK(decoder != nullptr);
            completed = true;
            break;
        }
    }
    CHECK(completed);
}

void sweep_feed_oom(const uint8_t* payload, std::size_t size, bool capture_event) {
    constexpr std::size_t kMaxSweep = 4096;
    bool completed = false;
    for (std::size_t fail_idx = 0; fail_idx < kMaxSweep; ++fail_idx) {
        acb_decoder* decoder = acb_decoder_create();
        CHECK(decoder != nullptr);
        if (!decoder) {
            return;
        }

        acb_caption_summary summary = poisoned_summary();
        acb_caption_event* event = reinterpret_cast<acb_caption_event*>(0x1);
        int status = -1;
        bool triggered = false;
        bool escaped = false;
        try {
            ScopedFailOnAlloc oom(fail_idx);
            status = acb_decoder_feed(decoder, payload, size, 1000, &summary,
                                      capture_event ? &event : nullptr);
            triggered = oom.triggered();
        } catch (...) {
            escaped = true;
        }
        CHECK(!escaped);

        if (status == 0) {
            assert_summary_zeroed(summary);
            if (capture_event) {
                CHECK(event == nullptr);
            }
            acb_rendered_image img{};
            CHECK(acb_decoder_get_rendered_image(decoder, &img) == 0);
            CHECK(acb_decoder_copy_rendered_rgba(decoder, nullptr, 0) == 0);
        } else {
            CHECK(status == 2);
            if (capture_event) {
                CHECK(event != nullptr);
                acb_caption_event_destroy(event);
            }
        }
        acb_decoder_destroy(decoder);

        if (!triggered) {
            CHECK(status == 2);
            completed = true;
            break;
        }
    }
    CHECK(completed);
}

void test_bad_alloc_sweep_feed() {
    sweep_feed_oom(sample_data_1, sizeof(sample_data_1), true);
    sweep_feed_oom(sample_data_1, sizeof(sample_data_1), false);
    sweep_feed_oom(sample_data_drcs_1, sizeof(sample_data_drcs_1), true);
}

}  // namespace

int main() {
    // Warm up one-time platform/DirectWrite initialization before OOM sweeps.
    {
        acb_decoder* warmup = acb_decoder_create();
        CHECK(warmup != nullptr);
        if (warmup) {
            acb_caption_summary summary{};
            acb_caption_event* event = nullptr;
            CHECK(acb_decoder_feed(warmup, sample_data_1, sizeof(sample_data_1), 0, &summary,
                                   &event) == 2);
            acb_caption_event_destroy(event);
            acb_decoder_destroy(warmup);
        }
    }

    test_null_and_bounds_all_entry_points();
    test_normal_decode_and_invalid_payload();
    test_bad_alloc_sweep_create();
    test_bad_alloc_sweep_feed();

    if (g_failures != 0) {
        std::cerr << g_failures << " test check(s) failed\n";
        return 1;
    }
    std::cout << "All arib_caption_bridge tests passed.\n";
    return 0;
}
