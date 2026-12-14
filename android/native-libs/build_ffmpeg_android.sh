#!/usr/bin/env bash
# Cross-compile stripped LGPL arm64-v8a ffmpeg and ffprobe binaries packaged as
# libffmpeg.so / libffprobe.so so Android 10+ W^X permits execution from nativeLibraryDir.
#
# Strict licensing: ZERO GPL/nonfree flags (--enable-gpl, --enable-nonfree, libx264,
# libx265, libxvid are intentionally forbidden).
#
# Usage:
#   ANDROID_NDK_HOME=/path/to/ndk/27.2.12479018 ./build_ffmpeg_android.sh
#
# Optional prebuilt LGPL codec prefixes (installed with pkg-config or include/lib):
#   OPENH264_PREFIX=/path/to/openh264-arm64  (LGPL BSD H.264 encoder)
#   LAME_PREFIX=/path/to/lame-arm64          (LGPL MP3 encoder)
#   VPX_PREFIX=/path/to/libvpx-arm64         (BSD VP8/VP9 encoder)
#   OPUS_PREFIX=/path/to/opus-arm64          (BSD Opus encoder)

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"
FFMPEG_VERSION="${FFMPEG_VERSION:-7.1}"
ANDROID_API="${ANDROID_API:-26}"
BUILD_DIR="${BUILD_DIR:-${SCRIPT_DIR}/build-arm64}"
OUT_DIR="${OUT_DIR:-${REPO_ROOT}/android/app/src/main/jniLibs/arm64-v8a}"

if [[ -z "${ANDROID_NDK_HOME:-}" ]]; then
  if [[ -n "${ANDROID_HOME:-}" && -d "${ANDROID_HOME}/ndk/27.2.12479018" ]]; then
    ANDROID_NDK_HOME="${ANDROID_HOME}/ndk/27.2.12479018"
  else
    echo "ERROR: Set ANDROID_NDK_HOME to Android NDK r27 (e.g. 27.2.12479018)." >&2
    exit 1
  fi
fi

HOST_OS="$(uname -s | tr '[:upper:]' '[:lower:]')"
case "${HOST_OS}" in
  linux*)  HOST_TAG="linux-x86_64" ;;
  darwin*) HOST_TAG="darwin-x86_64" ;;
  *)
    echo "ERROR: Unsupported host OS '${HOST_OS}'. Run on Linux/macOS/WSL." >&2
    exit 1
    ;;
esac

TOOLCHAIN="${ANDROID_NDK_HOME}/toolchains/llvm/prebuilt/${HOST_TAG}"
CC="${TOOLCHAIN}/bin/aarch64-linux-android${ANDROID_API}-clang"
CXX="${TOOLCHAIN}/bin/aarch64-linux-android${ANDROID_API}-clang++"
AR="${TOOLCHAIN}/bin/llvm-ar"
NM="${TOOLCHAIN}/bin/llvm-nm"
RANLIB="${TOOLCHAIN}/bin/llvm-ranlib"
STRIP="${TOOLCHAIN}/bin/llvm-strip"
READELF="${TOOLCHAIN}/bin/llvm-readelf"

for tool in "${CC}" "${AR}" "${STRIP}" "${READELF}"; do
  if [[ ! -x "${tool}" ]]; then
    echo "ERROR: Missing NDK tool: ${tool}" >&2
    exit 1
  fi
done

mkdir -p "${BUILD_DIR}" "${OUT_DIR}"
SRC_TARBALL="${BUILD_DIR}/ffmpeg-${FFMPEG_VERSION}.tar.xz"
SRC_DIR="${BUILD_DIR}/ffmpeg-${FFMPEG_VERSION}"

if [[ ! -d "${SRC_DIR}" ]]; then
  if [[ ! -f "${SRC_TARBALL}" ]]; then
    echo "Downloading FFmpeg ${FFMPEG_VERSION}..."
    curl -fsSL "https://ffmpeg.org/releases/ffmpeg-${FFMPEG_VERSION}.tar.xz" -o "${SRC_TARBALL}"
  fi
  tar -xf "${SRC_TARBALL}" -C "${BUILD_DIR}"
fi

# 16 KB ELF page alignment required for Android 15+ devices.
EXTRA_CFLAGS="-O2 -fPIC -DANDROID -D__ANDROID_API__=${ANDROID_API}"
EXTRA_LDFLAGS="-Wl,-z,max-page-size=16384 -Wl,-z,common-page-size=16384 -Wl,--gc-sections -pie"

CONFIGURE_FLAGS=(
  --target-os=android
  --arch=aarch64
  --cpu=armv8-a
  --enable-cross-compile
  --cc="${CC}"
  --cxx="${CXX}"
  --ar="${AR}"
  --nm="${NM}"
  --ranlib="${RANLIB}"
  --strip="${STRIP}"
  --sysroot="${TOOLCHAIN}/sysroot"
  --enable-pic
  --enable-static
  --disable-shared
  --enable-small
  --disable-debug
  --disable-doc
  --disable-htmlpages
  --disable-manpages
  --disable-podpages
  --disable-txtpages
  --disable-everything
  --disable-network
  --disable-avdevice
  --disable-postproc
  --disable-symver
  --enable-avcodec
  --enable-avformat
  --enable-avutil
  --enable-avfilter
  --enable-swresample
  --enable-swscale
  --enable-jni
  --enable-mediacodec
  --enable-zlib
  --enable-protocol=file,pipe
  --enable-demuxer=mov,matroska,avi,gif,apng,mp3,wav,aac,flac,ogg,image2,png_pipe,mjpeg
  --enable-muxer=mp4,mov,matroska,webm,avi,gif,apng,mp3,wav,adts,flac,ogg,ipod,null
  --enable-decoder=h264,hevc,vp8,vp9,mpeg4,gif,apng,png,mjpeg,webp,aac,mp3,mp3float,flac,vorbis,opus,pcm_s16le,pcm_s24le,pcm_s32le,pcm_u8,pcm_f32le,alac
  --enable-encoder=h264_mediacodec,mpeg4,gif,apng,png,mjpeg,aac,flac,pcm_s16le
  --enable-parser=h264,hevc,vp8,vp9,mpeg4video,mjpeg,aac,mpegaudio,flac,vorbis,opus,gif,png
  --enable-bsf=h264_mp4toannexb,aac_adtstoasc,extract_extradata
  --enable-filter=buffer,abuffer,buffersink,abuffersink,scale,fps,format,pad,palettegen,paletteuse,aresample,aformat,trim,atrim,null,anull,copy
  --enable-ffmpeg
  --enable-ffprobe
  --disable-ffplay
)

# Optional LGPL/BSD external codec libraries (never GPL/nonfree).
# LAME_PREFIX, VPX_PREFIX, and OPUS_PREFIX supply mp3, webm, and ogg encoding
# (native experimental vorbis/opus encoders are intentionally omitted).
if [[ -n "${OPENH264_PREFIX:-}" && -d "${OPENH264_PREFIX}" ]]; then
  CONFIGURE_FLAGS+=(--enable-libopenh264 --enable-encoder=libopenh264)
  EXTRA_CFLAGS="${EXTRA_CFLAGS} -I${OPENH264_PREFIX}/include"
  EXTRA_LDFLAGS="${EXTRA_LDFLAGS} -L${OPENH264_PREFIX}/lib"
fi
if [[ -n "${LAME_PREFIX:-}" && -d "${LAME_PREFIX}" ]]; then
  CONFIGURE_FLAGS+=(--enable-libmp3lame --enable-encoder=libmp3lame)
  EXTRA_CFLAGS="${EXTRA_CFLAGS} -I${LAME_PREFIX}/include"
  EXTRA_LDFLAGS="${EXTRA_LDFLAGS} -L${LAME_PREFIX}/lib"
fi
if [[ -n "${VPX_PREFIX:-}" && -d "${VPX_PREFIX}" ]]; then
  CONFIGURE_FLAGS+=(--enable-libvpx --enable-encoder=libvpx_vp9,libvpx_vp8)
  EXTRA_CFLAGS="${EXTRA_CFLAGS} -I${VPX_PREFIX}/include"
  EXTRA_LDFLAGS="${EXTRA_LDFLAGS} -L${VPX_PREFIX}/lib"
fi
if [[ -n "${OPUS_PREFIX:-}" && -d "${OPUS_PREFIX}" ]]; then
  CONFIGURE_FLAGS+=(--enable-libopus --enable-encoder=libopus)
  EXTRA_CFLAGS="${EXTRA_CFLAGS} -I${OPUS_PREFIX}/include"
  EXTRA_LDFLAGS="${EXTRA_LDFLAGS} -L${OPUS_PREFIX}/lib"
fi

OBJ_DIR="${BUILD_DIR}/obj"
rm -rf "${OBJ_DIR}"
mkdir -p "${OBJ_DIR}"
pushd "${OBJ_DIR}" >/dev/null

"${SRC_DIR}/configure" \
  "${CONFIGURE_FLAGS[@]}" \
  --extra-cflags="${EXTRA_CFLAGS}" \
  --extra-ldflags="${EXTRA_LDFLAGS}"

make -j"$(getconf _NPROCESSORS_ONLN 2>/dev/null || echo 4)" ffmpeg ffprobe

# Package as lib*.so so Android extracts/executes them from nativeLibraryDir.
cp ffmpeg "${OUT_DIR}/libffmpeg.so"
cp ffprobe "${OUT_DIR}/libffprobe.so"
popd >/dev/null

"${STRIP}" --strip-all "${OUT_DIR}/libffmpeg.so" "${OUT_DIR}/libffprobe.so"
chmod 0755 "${OUT_DIR}/libffmpeg.so" "${OUT_DIR}/libffprobe.so"

# Verify 16 KB PT_LOAD alignment on both output binaries.
for bin in "${OUT_DIR}/libffmpeg.so" "${OUT_DIR}/libffprobe.so"; do
  echo "Checking 16 KB ELF alignment: ${bin}"
  "${READELF}" -lW "${bin}" | awk '
    /^[[:space:]]*LOAD[[:space:]]/ {
      align = $NF
      sub(/^0x/, "", align)
      val = strtonum("0x" align)
      if (val < 16384 || val % 16384 != 0) {
        printf "ERROR: Unaligned PT_LOAD (0x%x): %s\n", val, $0 > "/dev/stderr"
        bad = 1
      }
      count++
    }
    END {
      if (count == 0) { print "ERROR: No PT_LOAD segments found" > "/dev/stderr"; exit 1 }
      if (bad) exit 1
      printf "OK: %d PT_LOAD segments aligned >= 16 KB\n", count
    }
  '
done

ls -lh "${OUT_DIR}/libffmpeg.so" "${OUT_DIR}/libffprobe.so"
