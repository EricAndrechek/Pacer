# app-code-paths.sh — the one definition of "app code": what ends up in the
# bundle. Sourced (not run) by bin/dev-install.sh (the install stamp),
# bin/build-git-info.sh (dirty flag, release-equivalent label) and
# bin/ship.sh (soak check, release install). Tests are not in the app, so a
# test-only change is not an app change (it blocked 0.9.12 on 2026-12-03).
APP_CODE_PATHS=(App PacerCore ':(exclude)PacerCore/Tests' Widgets Relauncher CLI Skills project.yml Vendor/duckdb-version.txt)
