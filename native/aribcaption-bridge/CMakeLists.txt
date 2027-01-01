cmake_minimum_required(VERSION 3.24)
project(arib_caption_bridge LANGUAGES C CXX)

add_subdirectory(${CMAKE_CURRENT_SOURCE_DIR}/../../third_party/libaribcaption libaribcaption)

add_library(arib_caption_bridge STATIC src/bridge.cpp)
target_compile_features(arib_caption_bridge PUBLIC cxx_std_17)
if(MSVC)
    target_compile_options(arib_caption_bridge PRIVATE /EHs)
    if(NOT ARIBCC_NO_EXCEPTIONS)
        target_compile_options(aribcaption PRIVATE /EHs)
    endif()
endif()
target_include_directories(arib_caption_bridge PUBLIC include)
# The bridge is consumed as a static archive by Cargo.  Keep aribcaption and
# its platform font/runtime dependencies on the consumer link interface;
# PRIVATE would hide the transitive libraries on Linux and macOS.
target_link_libraries(arib_caption_bridge PUBLIC aribcaption)

install(TARGETS arib_caption_bridge aribcaption ARCHIVE DESTINATION lib)
install(FILES include/arib_caption_bridge.h DESTINATION include)

option(ACB_BUILD_TESTS "Build aribcaption-bridge C++ unit tests" OFF)
if(ACB_BUILD_TESTS)
    enable_testing()
    add_executable(arib_caption_bridge_tests tests/bridge_test.cpp)
    target_compile_features(arib_caption_bridge_tests PRIVATE cxx_std_17)
    target_include_directories(arib_caption_bridge_tests PRIVATE
        ${CMAKE_CURRENT_SOURCE_DIR}/../../third_party/libaribcaption/test/sample_data/include
    )
    if(MSVC)
        target_compile_options(arib_caption_bridge_tests PRIVATE /EHs /W4)
    else()
        target_compile_options(arib_caption_bridge_tests PRIVATE -Wall -Wextra)
    endif()
    target_link_libraries(arib_caption_bridge_tests PRIVATE arib_caption_bridge)
    add_test(NAME arib_caption_bridge_tests COMMAND arib_caption_bridge_tests)
endif()
