#!/usr/bin/env bash
# Measures the four, one after the other, with nothing else of them running.
here=$(cd "$(dirname "$0")" && pwd)
cd "$here/.."
for toolkit in ${TOOLKITS:-iced slint gpui tauri}; do
  "$here/measure.sh" "$toolkit" -- "$PWD/$toolkit/target/release/pacer-$toolkit" >"${RUN:-$HOME/w/run}/measure-$toolkit.out" 2>&1
done
echo ALL-DONE >"${RUN:-$HOME/w/run}/all-done"
