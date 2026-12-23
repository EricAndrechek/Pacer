#!/usr/bin/env bash
# The software renderers each toolkit can switch to at run time, measured the shorter way
# (QUICK=1): what a machine without a working GPU driver would get instead of llvmpipe.
here=$(cd "$(dirname "$0")" && pwd)
cd "$here/.."
RUN=${RUN:-$HOME/w/run}
export QUICK=1
ICED_BACKEND=tiny-skia "$here/measure.sh" iced-tiny-skia -- "$PWD/iced/target/release/pacer-iced" >"$RUN/measure-iced-tiny-skia.out" 2>&1
SLINT_BACKEND=winit-software "$here/measure.sh" slint-software -- "$PWD/slint/target/release/pacer-slint" >"$RUN/measure-slint-software.out" 2>&1
WEBKIT_DISABLE_COMPOSITING_MODE=1 "$here/measure.sh" tauri-no-compositing -- "$PWD/tauri/target/release/pacer-tauri" >"$RUN/measure-tauri-no-compositing.out" 2>&1
echo VARIANTS-DONE >"$RUN/variants-done"
"$here/cold.sh" iced slint gpui tauri >"$RUN/cold.out" 2>&1
echo COLD-DONE >"$RUN/cold-done"
