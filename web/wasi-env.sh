# wasi-env.sh - source it to build Lua (the `scripts` feature) for the browser.
#
#   WASI_SDK_PATH=/path/to/wasi-sdk-34.0-<host> . web/wasi-env.sh
#
# The Luau engine is C++. For wasm32-unknown-unknown it is compiled with the WASI SDK's clang
# against the SDK's C and C++ libraries (wasm32-wasip1), with WebAssembly exception handling,
# which Luau's errors use. This sets the compilers and flags for that target only; native
# builds are unaffected. The page supplies the few WASI functions the C library calls
# (web/wasi.mjs). Adapted from mlua's own wasm32 build notes (docs/wasm32.md in mlua).
: "${WASI_SDK_PATH:?set WASI_SDK_PATH to an unpacked WASI SDK (version 34)}"
[ -x "$WASI_SDK_PATH/bin/clang++" ] || { echo "wasi-env: no clang++ in $WASI_SDK_PATH/bin" >&2; return 1 2>/dev/null || exit 1; }
_wasi_lib="$WASI_SDK_PATH/share/wasi-sysroot/lib/wasm32-wasip1"
export CC_wasm32_unknown_unknown="$WASI_SDK_PATH/bin/clang"
export CXX_wasm32_unknown_unknown="$WASI_SDK_PATH/bin/clang++"
export AR_wasm32_unknown_unknown="$WASI_SDK_PATH/bin/llvm-ar"
export CXXSTDLIB_wasm32_unknown_unknown="c++"
export CFLAGS_wasm32_unknown_unknown="--target=wasm32-wasip1"
# The standard (exnref) exception ABI the SDK's libraries are built with.
export LUAU_CXXFLAGS="--target=wasm32-wasip1 -fexceptions -fwasm-exceptions -mllvm -wasm-use-legacy-eh=false"
export CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS="-Lnative=$_wasi_lib/eh -Lnative=$_wasi_lib -lstatic=c++abi -lstatic=unwind -lstatic=wasi-emulated-process-clocks -lstatic=c"
unset _wasi_lib
