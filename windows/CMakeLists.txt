# Windows 输入法（TSF 文本服务 DLL）。只在 Windows 上用 MSVC 编，步骤见 docs/WINDOWS.md：
#
#   set RUSTFLAGS=-C target-feature=+crt-static
#   cargo build --release -p wowtype-core
#   cmake -S windows -B build/windows -A x64
#   cmake --build build/windows --config Release
#
# 产物：build/windows/Release/wowtype.dll（输入法，regsvr32 注册）、wowtype-settings.exe（设置窗口）、
# wowtype-windows-harness.exe（按键测试）、
# wowtype-windows-config-dump.exe（设置契约，scripts/test-config-contract.py --windows 用）。
#
# 32 位的输入法（安装包里的 wowtype32.dll，给 64 位 Windows 上的 32 位应用用）：核心按 i686 编，再 -A Win32：
#
#   cargo build --release -p wowtype-core --target i686-pc-windows-msvc
#   cmake -S windows -B build/windows-x86 -A Win32 -DWOWTYPE_CORE_LIB=<…>/target/i686-pc-windows-msvc/release/wowtype_core.lib
#   cmake --build build/windows-x86 --config Release
#
# 32 位只编输入法 DLL 和测试，设置窗口只有 x64 的。
# 核心和 DLL 都静态链 C 运行库（/MT），输入法装进别人的进程里，不指望那边有 VC++ 运行库。
cmake_minimum_required(VERSION 3.21)
project(wowtype_windows LANGUAGES CXX RC)

if(NOT MSVC)
  message(FATAL_ERROR "windows/ 只能用 MSVC 编（Linux 上测和平台无关的部分用 windows/test.sh）")
endif()

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_MSVC_RUNTIME_LIBRARY "MultiThreaded$<$<CONFIG:Debug>:Debug>")

set(REPO ${CMAKE_CURRENT_SOURCE_DIR}/..)
set(WOWTYPE_CORE_LIB "${REPO}/target/release/wowtype_core.lib" CACHE FILEPATH
    "核心的静态库（cargo build --release -p wowtype-core，RUSTFLAGS 带 +crt-static）")
set(WOWTYPE_CORE_EXTRA_LIBS "" CACHE STRING
    "核心带语音（默认）时 cpal 要的 windows crate 的导入库 windows.0.52.0.lib；留空在 cargo 的 registry 里找")
option(WOWTYPE_WINDOWS_TESTS "编按键测试和设置导出" ON)

if(NOT EXISTS "${WOWTYPE_CORE_LIB}")
  message(FATAL_ERROR "没有 ${WOWTYPE_CORE_LIB}：先编核心（见文件开头）")
endif()

# 版本号跟着 core/Cargo.toml
file(STRINGS "${REPO}/core/Cargo.toml" version_line REGEX "^version = \"[0-9.]+\"" LIMIT_COUNT 1)
string(REGEX MATCH "[0-9]+\\.[0-9]+\\.[0-9]+" WOWTYPE_VERSION "${version_line}")
string(REPLACE "." "," WOWTYPE_VERSION_NUM "${WOWTYPE_VERSION},0")

add_compile_definitions(UNICODE _UNICODE NOMINMAX _WIN32_WINNT=0x0A00 WINVER=0x0A00 NTDDI_VERSION=0x0A000000)
add_compile_options("$<$<COMPILE_LANGUAGE:CXX>:/utf-8;/W4;/EHsc;/permissive-;/wd4100>")

# 核心（Rust 静态库）要的系统库：cargo rustc ... --print native-static-libs；
# synchronization 是 Rust 标准库的锁用的 WaitOnAddress / WakeByAddress*
set(CORE_SYSTEM_LIBS kernel32 ntdll userenv ws2_32 dbghelp legacy_stdio_definitions advapi32 bcrypt synchronization)
if(NOT WOWTYPE_CORE_EXTRA_LIBS)
  # 语音（cpal 的 WASAPI）经 windows crate 调系统 API，导入库在 windows_x86_64_msvc 这个 crate 里
  if(DEFINED ENV{CARGO_HOME})
    set(cargo_home "$ENV{CARGO_HOME}")
  else()
    set(cargo_home "$ENV{USERPROFILE}/.cargo")
  endif()
  file(TO_CMAKE_PATH "${cargo_home}" cargo_home)
  # x64、ARM64（cmake -A ARM64）、32 位（cmake -A Win32）各有各的导入库
  if(CMAKE_GENERATOR_PLATFORM STREQUAL "ARM64")
    set(windows_crate windows_aarch64_msvc)
  elseif(CMAKE_SIZEOF_VOID_P EQUAL 4)
    set(windows_crate windows_i686_msvc)
  else()
    set(windows_crate windows_x86_64_msvc)
  endif()
  file(GLOB windows_import_libs "${cargo_home}/registry/src/*/${windows_crate}-0.52.*/lib/windows.0.52.0.lib")
  if(windows_import_libs)
    list(GET windows_import_libs 0 WOWTYPE_CORE_EXTRA_LIBS)
    message(STATUS "windows crate 的导入库：${WOWTYPE_CORE_EXTRA_LIBS}")
  else()
    message(STATUS "没找到 windows.0.52.0.lib：核心不带语音编的话不要紧")
  endif()
endif()
list(APPEND CORE_SYSTEM_LIBS ${WOWTYPE_CORE_EXTRA_LIBS} ole32 oleaut32 avrt winmm)

add_library(wowtype_common STATIC
  src/common/app_update.cpp
  src/common/composer.cpp
  src/common/config.cpp
  src/common/keys.cpp
  src/common/look.cpp
  src/common/custom_words.cpp
  src/common/stats_view.cpp
  src/common/translate_engine.cpp
  src/common/voice.cpp)
target_include_directories(wowtype_common PUBLIC ${REPO}/core/include src/common)

add_library(wowtype SHARED
  src/tsf/candidate_window.cpp
  src/tsf/display_attribute.cpp
  src/tsf/dllmain.cpp
  src/tsf/engine_host.cpp
  src/tsf/globals.cpp
  src/tsf/langbar.cpp
  src/tsf/register.cpp
  src/tsf/text_service.cpp
  src/win/updater.cpp
  src/tsf/wowtype.def
  src/tsf/wowtype.rc)
target_link_libraries(wowtype PRIVATE wowtype_common "${WOWTYPE_CORE_LIB}" ${CORE_SYSTEM_LIBS}
  d2d1 dwrite dwmapi ole32 oleaut32 uuid user32 gdi32 shell32 advapi32 winhttp bcrypt)
target_compile_definitions(wowtype PRIVATE "$<$<COMPILE_LANGUAGE:CXX>:WOWTYPE_VERSION=\"${WOWTYPE_VERSION}\">")
target_compile_definitions(wowtype PRIVATE
  "$<$<COMPILE_LANGUAGE:RC>:WOWTYPE_VERSION_NUM=${WOWTYPE_VERSION_NUM}>"
  "$<$<COMPILE_LANGUAGE:RC>:WOWTYPE_VERSION_STR=\"${WOWTYPE_VERSION}\">")
if(CMAKE_SIZEOF_VOID_P EQUAL 4)
  # 32 位的装成 wowtype32.dll（windows/package.sh 改名），文件属性里写明
  target_compile_definitions(wowtype PRIVATE "$<$<COMPILE_LANGUAGE:RC>:WOWTYPE_32BIT>")
endif()

# 设置窗口：单独的进程，读写 wowtype.conf、custom.tsv、translate.key。只有 64 位的（32 位只编输入法 DLL）
if(NOT CMAKE_SIZEOF_VOID_P EQUAL 4)
  add_executable(wowtype-settings WIN32 src/settings/settings_app.cpp src/win/updater.cpp src/settings/settings.rc)
  # 自定义词页要核心整理编码、猜拼音（wowtype_custom_code、wowtype_guess_pinyin）
  target_compile_definitions(wowtype-settings PRIVATE "WOWTYPE_VERSION=\"${WOWTYPE_VERSION}\"")
  target_link_libraries(wowtype-settings PRIVATE wowtype_common "${WOWTYPE_CORE_LIB}" ${CORE_SYSTEM_LIBS}
    comctl32 comdlg32 shell32 ole32 user32 gdi32 bcrypt advapi32 winhttp dwmapi uxtheme)
endif()

if(WOWTYPE_WINDOWS_TESTS)
  add_executable(wowtype-windows-harness tests/composer_test.cpp)
  target_link_libraries(wowtype-windows-harness PRIVATE wowtype_common "${WOWTYPE_CORE_LIB}" ${CORE_SYSTEM_LIBS})
  add_executable(wowtype-windows-config-dump tests/config_dump.cpp)
  target_link_libraries(wowtype-windows-config-dump PRIVATE wowtype_common)
  # 端到端打字测试：要先装好输入法（CI 装完安装程序以后跑）
  add_executable(wowtype-windows-typing-test tests/typing_test.cpp)
  target_link_libraries(wowtype-windows-typing-test PRIVATE ole32 uuid user32)
  # 下载续传：配 tests/range_server.py（会掐断连接的服务器）跑
  add_executable(wowtype-windows-download-test tests/download_test.cpp src/win/updater.cpp)
  target_link_libraries(wowtype-windows-download-test PRIVATE wowtype_common bcrypt winhttp)
endif()
