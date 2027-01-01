#!/bin/sh
# MVFG's programs for Vulkan, from ../mvfg.hlsl: DXC=<a dxc with SPIR-V> sh compile.sh
# Then put the hash that `the_programs_are_those_of_the_source` names into source.blake3.
set -e
cd "$(dirname "$0")"
rm -f ./*.spv
made() { # the file, the shader's PASS, what it is compiled with besides
    { printf '#define PASS %s\n#define HDR false\n%s\n' "$2" "$3"; cat ../mvfg.hlsl; } > "$1.tmp.hlsl"
    "$DXC" -nologo -spirv -fspv-target-env=vulkan1.2 -fspv-use-unknown-image-format -fvk-use-dx-layout -HV 2018 -O3 -T cs_6_0 -E main \
        -Wno-logical-op-parentheses -fvk-t-shift 16 0 -fvk-u-shift 32 0 -fvk-s-shift 64 0 -Fo "$1.spv" "$1.tmp.hlsl"
    rm "$1.tmp.hlsl"
}
for pass in 0 1 2 3 4 5 6; do made $pass $pass "" & done
made 7 6 "#define REST" &
made 8 7 "" &
made 9 8 "" &
made 10 9 "" &
made 11 10 "" &
made 12 6 "#define PLAYER" &
wait
ls [0-9].spv 1[0-2].spv > /dev/null
