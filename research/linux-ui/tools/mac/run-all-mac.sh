#!/usr/bin/env bash
# Every prototype on macOS, one after another, with nothing else running. About 25 minutes each.
here=$(cd "$(dirname "$0")" && pwd)
proto=$(cd "$here/../.." && pwd)
RUN=${RUN:-$HOME/w/run}
mkdir -p "$RUN"
for name in ${TOOLKITS:-swiftui iced slint gpui tauri}; do
  case $name in
    swiftui) binary=$proto/swiftui/.build/release/pacer-swiftui-stripped ;;
    *) binary=$proto/$name/target/release/pacer-$name ;;
  esac
  # Only the web view's WebKit processes are the program's.
  webkit=0
  [ "$name" = tauri ] && webkit=1
  MACSTATS_WEBKIT=$webkit "$here/measure-mac.sh" "$name" -- "$binary" >"$RUN/measure-$name.out" 2>&1
done
echo done >"$RUN/all-done"
