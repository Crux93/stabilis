# SPDX-License-Identifier: GPL-3.0-or-later
# Builds the plugin for Windows and Linux (x86-64), the out-of-host harness and the test of the warp.
# Needs cargo and, on Windows, Visual Studio with C++; there, add the options in brackets.
#   cmake -S ofx -B BUILD -DSTABILIS_COMMIT=COMMIT [-A x64]
#   cmake --build BUILD [--config Release]
#   cmake --install BUILD --prefix FOLDER [--config Release]    makes FOLDER/Stabilis.ofx.bundle
#   BUILD/[Release/]harness BUILD/[Release/]Stabilis.ofx CLIP FRAME [FOCAL_MM]
# The macOS version has scripts: packaging/macos/build.sh, ofx/dev/build.sh, ofx/harness/build.sh.
cmake_minimum_required(VERSION 3.20)

get_filename_component(root "${CMAKE_CURRENT_SOURCE_DIR}/.." ABSOLUTE)
set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS "${root}/Cargo.toml")
file(STRINGS "${root}/Cargo.toml" version REGEX "^version = " LIMIT_COUNT 1)
string(REGEX MATCH "[0-9]+\\.[0-9]+\\.[0-9]+" version "${version}")
# Before project(), which presets Debug on Windows. The engine is a release build in any case.
set(CMAKE_BUILD_TYPE Release CACHE STRING "Kind of build")
project(Stabilis VERSION "${version}" LANGUAGES CXX)

set(STABILIS_COMMIT "development build" CACHE STRING "Commit of the source, for the plugin's log")
set(STABILIS_CARGO_TARGET_DIR "${root}/target" CACHE PATH "Folder for cargo's output")
option(STABILIS_TEST_ON_MACOS "Allow a build on macOS, only to test this file" OFF)
if(WIN32)
    set(triple x86_64-pc-windows-msvc)
    set(system_folder Win64)
    set(home "$ENV{USERPROFILE}")
elseif(APPLE)
    if(NOT STABILIS_TEST_ON_MACOS)
        message(FATAL_ERROR "On macOS build the plugin with packaging/macos/build.sh or ofx/dev/build.sh.")
    endif()
    set(triple aarch64-apple-darwin)
    set(system_folder MacOS)
    set(home "$ENV{HOME}")
else()
    set(triple x86_64-unknown-linux-gnu)
    set(system_folder Linux-x86-64)
    set(home "$ENV{HOME}")
endif()

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)
set(CMAKE_CXX_VISIBILITY_PRESET hidden)
set(CMAKE_VISIBILITY_INLINES_HIDDEN ON)
if(MSVC)
    set(CMAKE_MSVC_RUNTIME_LIBRARY MultiThreaded)  # static: the plugin needs no Visual C++ runtime
    add_compile_options("$<$<COMPILE_LANGUAGE:CXX>:/W4;/WX;/utf-8>")
    add_compile_definitions(_CRT_SECURE_NO_WARNINGS)  # sscanf, getenv and fopen are standard C++
else()
    add_compile_options(-Wall -Wextra -Werror)
endif()
if(NOT WIN32 AND NOT APPLE)
    # Resolve brings C++ libraries of its own: the plugin must not depend on theirs
    add_link_options(-static-libstdc++ -static-libgcc)
endif()

# The engine, a static library built by cargo.
# Panic messages carry source paths: the folders of this computer stay out of the plugin. The last
# matching prefix wins. The flags are in a file because paths may hold spaces and backslashes;
# flags in the environment would replace them.
if(DEFINED ENV{CARGO_HOME})
    set(cargo_home "$ENV{CARGO_HOME}")
else()
    set(cargo_home "${home}/.cargo")
endif()
find_program(CARGO cargo HINTS "${cargo_home}/bin" REQUIRED)
set(rustflags "'--remap-path-prefix=${home}=/home'")
string(APPEND rustflags ", '--remap-path-prefix=${cargo_home}=/cargo'")
string(APPEND rustflags ", '--remap-path-prefix=${root}=/stabilis'")
if(WIN32)
    string(APPEND rustflags ", '-Ctarget-feature=+crt-static'")
endif()
set(cargo_config "${CMAKE_CURRENT_BINARY_DIR}/cargo-config.toml")
file(WRITE "${cargo_config}" "[target.${triple}]\nrustflags = [${rustflags}]\n")

set(engine_name "${CMAKE_STATIC_LIBRARY_PREFIX}stabilis${CMAKE_STATIC_LIBRARY_SUFFIX}")
set(engine_file "${STABILIS_CARGO_TARGET_DIR}/${triple}/release/${engine_name}")
add_custom_target(engine_build  # always runs: cargo knows what has changed
    COMMAND "${CMAKE_COMMAND}" -E env --unset=RUSTFLAGS --unset=CARGO_ENCODED_RUSTFLAGS
            "${CARGO}" build --release --locked -p stabilis-ffi --target ${triple}
            --target-dir "${STABILIS_CARGO_TARGET_DIR}" --config "${cargo_config}"
    WORKING_DIRECTORY "${root}"  # rustup picks the pinned toolchain by the current folder
    BYPRODUCTS "${engine_file}"
    USES_TERMINAL VERBATIM)
add_library(engine STATIC IMPORTED)
add_dependencies(engine engine_build)
set_target_properties(engine PROPERTIES
    IMPORTED_LOCATION "${engine_file}"
    INTERFACE_INCLUDE_DIRECTORIES "${CMAKE_CURRENT_SOURCE_DIR}/include")
# The system libraries it needs, from: cargo rustc -p stabilis-ffi -- --print native-static-libs
if(WIN32)
    target_link_libraries(engine INTERFACE kernel32 ntdll userenv ws2_32 dbghelp)
elseif(APPLE)
    target_link_libraries(engine INTERFACE "-framework CoreFoundation")
else()
    find_package(Threads REQUIRED)
    target_link_libraries(engine INTERFACE Threads::Threads util rt m ${CMAKE_DL_LIBS})
endif()

include_directories(shell)
include_directories(SYSTEM third_party/openfx/include)

add_library(stabilis_ofx MODULE shell/stabilis_plugin.cpp shell/platform.cpp shell/warp_cpu.cpp)
set_target_properties(stabilis_ofx PROPERTIES PREFIX "" OUTPUT_NAME Stabilis SUFFIX .ofx)
set_source_files_properties(shell/stabilis_plugin.cpp PROPERTIES
    COMPILE_DEFINITIONS "STABILIS_COMMIT=\"${STABILIS_COMMIT}\"")
target_link_libraries(stabilis_ofx PRIVATE engine)
if(WIN32)
    # Exports are the functions marked STABILIS_EXPORT
    configure_file(cmake/version.rc.in version.rc @ONLY)
    target_sources(stabilis_ofx PRIVATE shell/banner_engine.cpp "${CMAKE_CURRENT_BINARY_DIR}/version.rc")
elseif(APPLE)
    enable_language(OBJCXX)
    target_sources(stabilis_ofx PRIVATE shell/banner.cpp shell/warp_metal.mm)
    set_source_files_properties(shell/warp_metal.mm PROPERTIES COMPILE_OPTIONS -fobjc-arc)
    target_link_libraries(stabilis_ofx PRIVATE
        "-framework Metal" "-framework Foundation" "-framework CoreGraphics" "-framework CoreText")
else()
    target_sources(stabilis_ofx PRIVATE shell/banner_engine.cpp)
    # nodelete: the engine's worker threads (rayon) never end, so their code has to stay in memory
    # when the host closes the plugin
    target_link_options(stabilis_ofx PRIVATE
        "LINKER:--version-script=${CMAKE_CURRENT_SOURCE_DIR}/cmake/exports.map"
        LINKER:--no-undefined LINKER:--gc-sections LINKER:-z,nodelete -s)
endif()

add_executable(harness harness/harness.cpp shell/platform.cpp)
target_link_libraries(harness PRIVATE engine)

add_executable(warp_test test/warp_test.cpp shell/warp_cpu.cpp shell/platform.cpp)
if(NOT WIN32 AND NOT APPLE)
    target_link_libraries(warp_test PRIVATE Threads::Threads)
endif()

set(contents Stabilis.ofx.bundle/Contents)
install(TARGETS stabilis_ofx LIBRARY DESTINATION ${contents}/${system_folder})
install(DIRECTORY shell/icon/ DESTINATION ${contents}/Resources)
install(FILES "${root}/LICENSE" DESTINATION ${contents}/Resources)
