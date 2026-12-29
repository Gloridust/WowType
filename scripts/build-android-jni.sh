#!/usr/bin/env bash
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
MANIFEST="${REPO_ROOT}/bindings/android-jni/Cargo.toml"
OUT_DIR="${REPO_ROOT}/mobile/android/app/src/main/jniLibs"
PLATFORM="${ANDROID_PLATFORM:-26}"
PROFILE="${PROFILE:-release}"

if ! command -v cargo-ndk >/dev/null 2>&1; then
    echo "未找到 cargo-ndk，请先执行: cargo install cargo-ndk" >&2
    exit 1
fi

BUILD_FLAGS=()
if [[ "${PROFILE}" == "release" ]]; then
    BUILD_FLAGS+=(--release)
fi

cargo ndk \
    --platform "${PLATFORM}" \
    -t arm64-v8a \
    -t armeabi-v7a \
    -t x86_64 \
    -o "${OUT_DIR}" \
    build --manifest-path "${MANIFEST}" "${BUILD_FLAGS[@]}"

# libwowtype_android_jni.so 已静态链接 wowtype-core 的 rlib，移除冗余的 libwowtype_core.so 减小 APK 体积
find "${OUT_DIR}" -name "libwowtype_core.so" -delete

echo "JNI libraries generated under: ${OUT_DIR}"
