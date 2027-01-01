#include "resub_aribtlv_bridge.h"

#include <aribtlv/aribtlv.h>

#include <cstdint>
#include <cstring>
#include <iostream>
#include <new>
#include <stdexcept>
#include <string>
#include <vector>

namespace {

int g_failures = 0;

void check(bool condition, const char* expr, int line) {
    if (!condition) {
        std::cerr << "FAIL line " << line << ": " << expr << '\n';
        ++g_failures;
    }
}

#define CHECK(cond) check((cond), #cond, __LINE__)

void append_u16(std::vector<uint8_t>& out, std::size_t value) {
    out.push_back(static_cast<uint8_t>((value >> 8) & 0xff));
    out.push_back(static_cast<uint8_t>(value & 0xff));
}

void append_u32(std::vector<uint8_t>& out, uint32_t value) {
    out.push_back(static_cast<uint8_t>((value >> 24) & 0xff));
    out.push_back(static_cast<uint8_t>((value >> 16) & 0xff));
    out.push_back(static_cast<uint8_t>((value >> 8) & 0xff));
    out.push_back(static_cast<uint8_t>(value & 0xff));
}

void append_u64(std::vector<uint8_t>& out, uint64_t value) {
    for (int shift = 56; shift >= 0; shift -= 8) {
        out.push_back(static_cast<uint8_t>((value >> shift) & 0xff));
    }
}

void append_descriptor(std::vector<uint8_t>& out, uint16_t tag,
                       const std::vector<uint8_t>& payload) {
    append_u16(out, tag);
    out.push_back(static_cast<uint8_t>(payload.size()));
    out.insert(out.end(), payload.begin(), payload.end());
}

void append_asset(std::vector<uint8_t>& out, uint16_t packet_id,
                  const char kind[4], const std::vector<uint8_t>& descriptors) {
    out.push_back(0);
    append_u32(out, 0);
    out.push_back(2);
    append_u16(out, packet_id);
    out.insert(out.end(), kind, kind + 4);
    out.push_back(0xfe);
    out.push_back(1);
    out.push_back(0);
    append_u16(out, packet_id);
    append_u16(out, descriptors.size());
    out.insert(out.end(), descriptors.begin(), descriptors.end());
}

std::vector<uint8_t> make_mmtp_packet(uint16_t packet_id, uint32_t sequence_number,
                                      uint8_t payload_type,
                                      const std::vector<uint8_t>& payload) {
    std::vector<uint8_t> packet = {0, static_cast<uint8_t>(payload_type & 0x3f)};
    append_u16(packet, packet_id);
    append_u32(packet, 0);
    append_u32(packet, sequence_number);
    packet.insert(packet.end(), payload.begin(), payload.end());
    return packet;
}

std::vector<uint8_t> tlv_for_mmtp(uint16_t context_id,
                                  const std::vector<uint8_t>& mmtp) {
    std::vector<uint8_t> payload = {
        static_cast<uint8_t>((context_id << 4) >> 8),
        static_cast<uint8_t>(context_id << 4),
        0x61,
    };
    payload.insert(payload.end(), mmtp.begin(), mmtp.end());
    std::vector<uint8_t> packet = {0x7f, 0x03};
    append_u16(packet, payload.size());
    packet.insert(packet.end(), payload.begin(), payload.end());
    return packet;
}

std::vector<uint8_t> b62_media_packet(uint32_t sequence_number,
                                      const std::vector<uint8_t>& mfu) {
    std::vector<uint8_t> mpu;
    append_u16(mpu, 6 + 14 + mfu.size());
    mpu.push_back(0x28);
    mpu.push_back(0);
    append_u32(mpu, 5);
    append_u32(mpu, 0);
    append_u32(mpu, 0);
    append_u32(mpu, 0);
    mpu.push_back(0);
    mpu.push_back(0);
    mpu.insert(mpu.end(), mfu.begin(), mfu.end());
    return tlv_for_mmtp(1, make_mmtp_packet(0xf330, sequence_number, 0, mpu));
}

std::vector<uint8_t> make_b62_mpt_packet() {
    std::vector<uint8_t> subtitle_descriptors;
    append_descriptor(subtitle_descriptors, 0x8011, {0x12, 0x30});
    append_descriptor(
        subtitle_descriptors, 0x8020,
        {0x00, 0x20, 0x30, 0x08, 'j', 'p', 'n', 0x02, 0x2a, 0x10, 0x00, 0x00,
         0x00, 0x05, 0x00, 0x00, 0x00, 0x64, 0x80, 0x00, 0x00, 0x00, 0x7f});
    std::vector<uint8_t> timestamp;
    append_u32(timestamp, 5);
    append_u64(timestamp, uint64_t{100} << 32);
    append_descriptor(subtitle_descriptors, 0x0001, timestamp);
    std::vector<uint8_t> extended_timestamp = {0x03};
    append_u32(extended_timestamp, 1000);
    append_u16(extended_timestamp, 3000);
    append_u32(extended_timestamp, 5);
    const std::vector<uint8_t> tail = {0, 0, 0, 1, 0, 0};
    extended_timestamp.insert(extended_timestamp.end(), tail.begin(), tail.end());
    append_descriptor(subtitle_descriptors, 0x8026, extended_timestamp);

    std::vector<uint8_t> mpt_body = {0xfc, 0x02, 0x00, 0x65, 0x00, 0x00, 0x01};
    append_asset(mpt_body, 0xf330, "stpp", subtitle_descriptors);

    std::vector<uint8_t> mpt = {0x20, 0x08};
    append_u16(mpt, mpt_body.size());
    mpt.insert(mpt.end(), mpt_body.begin(), mpt_body.end());

    std::vector<uint8_t> pa = {0x00, 0x00, 0x00};
    append_u32(pa, static_cast<uint32_t>(1 + mpt.size()));
    pa.push_back(0);
    pa.insert(pa.end(), mpt.begin(), mpt.end());

    std::vector<uint8_t> signalling_mmtp = {0x00, 0x02, 0xff, 0x02};
    append_u32(signalling_mmtp, 0);
    append_u32(signalling_mmtp, 1);
    signalling_mmtp.push_back(0);
    signalling_mmtp.push_back(0);
    signalling_mmtp.insert(signalling_mmtp.end(), pa.begin(), pa.end());
    return tlv_for_mmtp(1, signalling_mmtp);
}

std::vector<uint8_t> make_b62_stream(const std::vector<uint8_t>& document,
                                     const std::vector<uint8_t>* resource) {
    std::vector<uint8_t> stream = make_b62_mpt_packet();
    const uint8_t last_subsample = resource ? 1 : 0;
    std::vector<uint8_t> mfu = {0x30, 0x01, 0x00, last_subsample, 0x00};
    append_u16(mfu, document.size());
    mfu.insert(mfu.end(), document.begin(), document.end());
    std::vector<uint8_t> media = b62_media_packet(1, mfu);
    stream.insert(stream.end(), media.begin(), media.end());

    if (resource) {
        std::vector<uint8_t> res_mfu = {0x30, 0x01, 0x01, 0x01, 0x10};
        append_u16(res_mfu, resource->size());
        res_mfu.insert(res_mfu.end(), resource->begin(), resource->end());
        std::vector<uint8_t> res_media = b62_media_packet(2, res_mfu);
        stream.insert(stream.end(), res_media.begin(), res_media.end());
    }
    return stream;
}

enum class ThrowMode {
    None,
    BadAlloc,
    RuntimeError,
    UnknownInt,
};

struct TestState {
    ThrowMode on_track_throw = ThrowMode::None;
    ThrowMode on_caption_throw = ThrowMode::None;
    ThrowMode on_error_throw = ThrowMode::None;
    const char* runtime_message = "boom";

    int track_calls = 0;
    int caption_calls = 0;
    int error_calls = 0;
    bool saw_resource = false;
    int32_t last_error_event_code = 0;
    uint8_t last_error_recoverable = 1;
    std::string last_error_event_message;
};

[[noreturn]] void trigger_throw(ThrowMode mode, const char* msg) {
    switch (mode) {
        case ThrowMode::BadAlloc:
            throw std::bad_alloc();
        case ThrowMode::RuntimeError:
            throw std::runtime_error(msg);
        case ThrowMode::UnknownInt:
            throw 42;
        case ThrowMode::None:
            break;
    }
    throw std::runtime_error("unreachable");
}

void cb_on_track(void* opaque, const resub_aribtlv_subtitle_track*) {
    auto* state = static_cast<TestState*>(opaque);
    ++state->track_calls;
    if (state->on_track_throw != ThrowMode::None) {
        trigger_throw(state->on_track_throw, state->runtime_message);
    }
}

void cb_on_caption(void* opaque, const resub_aribtlv_caption_unit* unit) {
    auto* state = static_cast<TestState*>(opaque);
    ++state->caption_calls;
    if (unit && unit->resource_count > 0 && unit->resources != nullptr) {
        state->saw_resource = true;
    }
    if (state->on_caption_throw != ThrowMode::None) {
        trigger_throw(state->on_caption_throw, state->runtime_message);
    }
}

void cb_on_error(void* opaque, const resub_aribtlv_error* error) {
    auto* state = static_cast<TestState*>(opaque);
    ++state->error_calls;
    if (error) {
        state->last_error_event_code = error->code;
        state->last_error_recoverable = error->recoverable;
        state->last_error_event_message = error->message ? error->message : "";
    }
    if (state->on_error_throw != ThrowMode::None) {
        trigger_throw(state->on_error_throw, state->runtime_message);
    }
}

resub_aribtlv_callbacks make_callbacks() {
    resub_aribtlv_callbacks callbacks{};
    callbacks.struct_size = sizeof(callbacks);
    callbacks.on_track = cb_on_track;
    callbacks.on_caption = cb_on_caption;
    callbacks.on_error = cb_on_error;
    return callbacks;
}

void test_abi_and_invalid_args() {
    CHECK(resub_aribtlv_bridge_abi_version() == RESUB_ARIBTLV_BRIDGE_ABI_VERSION);
    CHECK(resub_aribtlv_create(nullptr, nullptr) == nullptr);

    resub_aribtlv_callbacks bad_callbacks = make_callbacks();
    bad_callbacks.struct_size = 1;
    CHECK(resub_aribtlv_create(&bad_callbacks, nullptr) == nullptr);

    resub_aribtlv_destroy(nullptr);
    CHECK(resub_aribtlv_push(nullptr, nullptr, 0) == ARIBTLV_ERROR_INVALID_ARGUMENT);
    CHECK(resub_aribtlv_flush(nullptr) == ARIBTLV_ERROR_INVALID_ARGUMENT);
    const char* null_err = resub_aribtlv_last_error(nullptr);
    CHECK(null_err != nullptr && std::strlen(null_err) > 0);

    TestState state;
    const resub_aribtlv_callbacks callbacks = make_callbacks();
    resub_aribtlv_demuxer* demuxer = resub_aribtlv_create(&callbacks, &state);
    CHECK(demuxer != nullptr);
    if (!demuxer) {
        return;
    }

    CHECK(resub_aribtlv_push(demuxer, nullptr, 4) == ARIBTLV_ERROR_INVALID_ARGUMENT);
    CHECK(resub_aribtlv_push(demuxer, nullptr, 0) == ARIBTLV_OK);
    CHECK(resub_aribtlv_flush(demuxer) == ARIBTLV_OK);
    CHECK(std::strlen(resub_aribtlv_last_error(demuxer)) == 0);

    resub_aribtlv_destroy(demuxer);
}

void test_normal_demux_with_resource() {
    const std::string doc =
        "<?xml version=\"1.0\"?><tt xmlns=\"http://www.w3.org/ns/ttml\">"
        "<body><div><p begin=\"0s\" end=\"1s\">caption</p></div></body></tt>";
    const std::vector<uint8_t> doc_bytes(doc.begin(), doc.end());
    const std::vector<uint8_t> resource = {0x89, 'P', 'N', 'G', 0x0d, 0x0a, 0x1a, 0x0a};
    const std::vector<uint8_t> stream = make_b62_stream(doc_bytes, &resource);

    TestState state;
    const resub_aribtlv_callbacks callbacks = make_callbacks();
    resub_aribtlv_demuxer* demuxer = resub_aribtlv_create(&callbacks, &state);
    CHECK(demuxer != nullptr);
    if (!demuxer) {
        return;
    }

    CHECK(resub_aribtlv_push(demuxer, stream.data(), stream.size()) == ARIBTLV_OK);
    CHECK(resub_aribtlv_flush(demuxer) == ARIBTLV_OK);
    CHECK(state.track_calls >= 1);
    CHECK(state.caption_calls == 1);
    CHECK(state.saw_resource);
    CHECK(state.error_calls == 0);

    resub_aribtlv_destroy(demuxer);
}

void test_on_track_exceptions() {
    std::vector<uint8_t> mpt = make_b62_mpt_packet();
    // Append a minimal TLV null/padding packet so libaribtlv processes the MPT
    // immediately inside resub_aribtlv_push without waiting for flush.
    const std::vector<uint8_t> padding = {0x7f, 0xff, 0x00, 0x00};
    mpt.insert(mpt.end(), padding.begin(), padding.end());
    const resub_aribtlv_callbacks callbacks = make_callbacks();

    // 1. std::bad_alloc -> -2
    {
        TestState state;
        state.on_track_throw = ThrowMode::BadAlloc;
        resub_aribtlv_demuxer* demuxer = resub_aribtlv_create(&callbacks, &state);
        CHECK(demuxer != nullptr);
        if (demuxer) {
            const int rc = resub_aribtlv_push(demuxer, mpt.data(), mpt.size());
            CHECK(rc == ARIBTLV_ERROR_OUT_OF_MEMORY);
            CHECK(state.track_calls >= 1);
            CHECK(state.error_calls >= 1);
            CHECK(state.last_error_event_code == ARIBTLV_ERROR_OUT_OF_MEMORY);
            CHECK(state.last_error_recoverable == 0);
            const char* err = resub_aribtlv_last_error(demuxer);
            CHECK(err != nullptr && std::strlen(err) > 0);
            resub_aribtlv_destroy(demuxer);
        }
    }

    // 2. std::runtime_error -> -4 with message
    {
        TestState state;
        state.on_track_throw = ThrowMode::RuntimeError;
        state.runtime_message = "track boom";
        resub_aribtlv_demuxer* demuxer = resub_aribtlv_create(&callbacks, &state);
        CHECK(demuxer != nullptr);
        if (demuxer) {
            const int rc = resub_aribtlv_push(demuxer, mpt.data(), mpt.size());
            CHECK(rc == ARIBTLV_ERROR_INTERNAL);
            const char* err = resub_aribtlv_last_error(demuxer);
            CHECK(err != nullptr && std::strstr(err, "track boom") != nullptr);
            resub_aribtlv_destroy(demuxer);
        }
    }

    // 3. Non-std::exception -> -4
    {
        TestState state;
        state.on_track_throw = ThrowMode::UnknownInt;
        resub_aribtlv_demuxer* demuxer = resub_aribtlv_create(&callbacks, &state);
        CHECK(demuxer != nullptr);
        if (demuxer) {
            const int rc = resub_aribtlv_push(demuxer, mpt.data(), mpt.size());
            CHECK(rc == ARIBTLV_ERROR_INTERNAL);
            const char* err = resub_aribtlv_last_error(demuxer);
            CHECK(err != nullptr && std::strlen(err) > 0);
            resub_aribtlv_destroy(demuxer);
        }
    }
}

void test_on_caption_exceptions() {
    const std::string doc =
        "<?xml version=\"1.0\"?><tt xmlns=\"http://www.w3.org/ns/ttml\">"
        "<body><div><p begin=\"0s\" end=\"1s\">caption</p></div></body></tt>";
    const std::vector<uint8_t> doc_bytes(doc.begin(), doc.end());
    const std::vector<uint8_t> resource = {0x89, 'P', 'N', 'G', 0x0d, 0x0a, 0x1a, 0x0a};
    const std::vector<uint8_t> stream = make_b62_stream(doc_bytes, &resource);
    const resub_aribtlv_callbacks callbacks = make_callbacks();

    // 1. std::bad_alloc -> -2
    {
        TestState state;
        state.on_caption_throw = ThrowMode::BadAlloc;
        resub_aribtlv_demuxer* demuxer = resub_aribtlv_create(&callbacks, &state);
        CHECK(demuxer != nullptr);
        if (demuxer) {
            const int rc = resub_aribtlv_push(demuxer, stream.data(), stream.size());
            CHECK(rc == ARIBTLV_ERROR_OUT_OF_MEMORY);
            CHECK(state.caption_calls == 1);
            CHECK(state.saw_resource);
            CHECK(state.error_calls == 1);
            CHECK(state.last_error_event_code == ARIBTLV_ERROR_OUT_OF_MEMORY);
            CHECK(state.last_error_recoverable == 0);
            const char* err = resub_aribtlv_last_error(demuxer);
            CHECK(err != nullptr && std::strlen(err) > 0);
            resub_aribtlv_destroy(demuxer);
        }
    }

    // 2. std::runtime_error -> -4
    {
        TestState state;
        state.on_caption_throw = ThrowMode::RuntimeError;
        state.runtime_message = "caption boom";
        resub_aribtlv_demuxer* demuxer = resub_aribtlv_create(&callbacks, &state);
        CHECK(demuxer != nullptr);
        if (demuxer) {
            const int rc = resub_aribtlv_push(demuxer, stream.data(), stream.size());
            CHECK(rc == ARIBTLV_ERROR_INTERNAL);
            const char* err = resub_aribtlv_last_error(demuxer);
            CHECK(err != nullptr && std::strstr(err, "caption boom") != nullptr);
            resub_aribtlv_destroy(demuxer);
        }
    }

    // 3. Non-std::exception -> -4
    {
        TestState state;
        state.on_caption_throw = ThrowMode::UnknownInt;
        resub_aribtlv_demuxer* demuxer = resub_aribtlv_create(&callbacks, &state);
        CHECK(demuxer != nullptr);
        if (demuxer) {
            const int rc = resub_aribtlv_push(demuxer, stream.data(), stream.size());
            CHECK(rc == ARIBTLV_ERROR_INTERNAL);
            const char* err = resub_aribtlv_last_error(demuxer);
            CHECK(err != nullptr && std::strlen(err) > 0);
            resub_aribtlv_destroy(demuxer);
        }
    }

    // 4. Nested throw: on_caption throws std::bad_alloc AND on_error throws std::runtime_error.
    // Must not crash or overwrite the first ARIBTLV_ERROR_OUT_OF_MEMORY error.
    {
        TestState state;
        state.on_caption_throw = ThrowMode::BadAlloc;
        state.on_error_throw = ThrowMode::RuntimeError;
        state.runtime_message = "nested error boom";
        resub_aribtlv_demuxer* demuxer = resub_aribtlv_create(&callbacks, &state);
        CHECK(demuxer != nullptr);
        if (demuxer) {
            const int rc = resub_aribtlv_push(demuxer, stream.data(), stream.size());
            CHECK(rc == ARIBTLV_ERROR_OUT_OF_MEMORY);
            CHECK(state.error_calls == 1);
            const char* err = resub_aribtlv_last_error(demuxer);
            CHECK(err != nullptr && std::strlen(err) > 0);
            CHECK(std::strstr(err, "nested error boom") == nullptr);
            resub_aribtlv_destroy(demuxer);
        }
    }
}

void test_on_error_exceptions() {
    const uint8_t incomplete_tlv[] = {0x7f, 0x03, 0x00, 0x08, 0x00};
    const resub_aribtlv_callbacks callbacks = make_callbacks();

    // 1. on_error throws std::runtime_error during flush -> -4, no recursion
    {
        TestState state;
        state.on_error_throw = ThrowMode::RuntimeError;
        state.runtime_message = "error cb boom";
        resub_aribtlv_demuxer* demuxer = resub_aribtlv_create(&callbacks, &state);
        CHECK(demuxer != nullptr);
        if (demuxer) {
            CHECK(resub_aribtlv_push(demuxer, incomplete_tlv, sizeof(incomplete_tlv)) == ARIBTLV_OK);
            const int rc = resub_aribtlv_flush(demuxer);
            CHECK(rc == ARIBTLV_ERROR_INTERNAL);
            CHECK(state.error_calls == 1);
            const char* err = resub_aribtlv_last_error(demuxer);
            CHECK(err != nullptr && std::strstr(err, "error cb boom") != nullptr);
            resub_aribtlv_destroy(demuxer);
        }
    }

    // 2. on_error throws std::bad_alloc during flush -> -2
    {
        TestState state;
        state.on_error_throw = ThrowMode::BadAlloc;
        resub_aribtlv_demuxer* demuxer = resub_aribtlv_create(&callbacks, &state);
        CHECK(demuxer != nullptr);
        if (demuxer) {
            CHECK(resub_aribtlv_push(demuxer, incomplete_tlv, sizeof(incomplete_tlv)) == ARIBTLV_OK);
            const int rc = resub_aribtlv_flush(demuxer);
            CHECK(rc == ARIBTLV_ERROR_OUT_OF_MEMORY);
            CHECK(state.error_calls == 1);
            const char* err = resub_aribtlv_last_error(demuxer);
            CHECK(err != nullptr && std::strlen(err) > 0);
            resub_aribtlv_destroy(demuxer);
        }
    }

    // 3. on_error throws non-std::exception during flush -> -4
    {
        TestState state;
        state.on_error_throw = ThrowMode::UnknownInt;
        resub_aribtlv_demuxer* demuxer = resub_aribtlv_create(&callbacks, &state);
        CHECK(demuxer != nullptr);
        if (demuxer) {
            CHECK(resub_aribtlv_push(demuxer, incomplete_tlv, sizeof(incomplete_tlv)) == ARIBTLV_OK);
            const int rc = resub_aribtlv_flush(demuxer);
            CHECK(rc == ARIBTLV_ERROR_INTERNAL);
            CHECK(state.error_calls == 1);
            const char* err = resub_aribtlv_last_error(demuxer);
            CHECK(err != nullptr && std::strlen(err) > 0);
            resub_aribtlv_destroy(demuxer);
        }
    }
}

void test_sticky_error_cleared_on_subsequent_call() {
    const std::string doc =
        "<?xml version=\"1.0\"?><tt xmlns=\"http://www.w3.org/ns/ttml\">"
        "<body><div><p begin=\"0s\" end=\"1s\">caption</p></div></body></tt>";
    const std::vector<uint8_t> doc_bytes(doc.begin(), doc.end());
    const std::vector<uint8_t> stream = make_b62_stream(doc_bytes, nullptr);
    const resub_aribtlv_callbacks callbacks = make_callbacks();

    TestState state;
    state.on_caption_throw = ThrowMode::RuntimeError;
    state.runtime_message = "transient boom";

    resub_aribtlv_demuxer* demuxer = resub_aribtlv_create(&callbacks, &state);
    CHECK(demuxer != nullptr);
    if (!demuxer) {
        return;
    }

    CHECK(resub_aribtlv_push(demuxer, stream.data(), stream.size()) == ARIBTLV_ERROR_INTERNAL);
    CHECK(std::strstr(resub_aribtlv_last_error(demuxer), "transient boom") != nullptr);

    state.on_caption_throw = ThrowMode::None;
    CHECK(resub_aribtlv_push(demuxer, nullptr, 0) == ARIBTLV_OK);
    CHECK(std::strlen(resub_aribtlv_last_error(demuxer)) == 0);
    CHECK(resub_aribtlv_flush(demuxer) == ARIBTLV_OK);
    CHECK(std::strlen(resub_aribtlv_last_error(demuxer)) == 0);

    resub_aribtlv_destroy(demuxer);
}

}  // namespace

int main() {
    test_abi_and_invalid_args();
    test_normal_demux_with_resource();
    test_on_track_exceptions();
    test_on_caption_exceptions();
    test_on_error_exceptions();
    test_sticky_error_cleared_on_subsequent_call();

    if (g_failures != 0) {
        std::cerr << g_failures << " test check(s) failed\n";
        return 1;
    }
    std::cout << "All resub_aribtlv_bridge tests passed.\n";
    return 0;
}
