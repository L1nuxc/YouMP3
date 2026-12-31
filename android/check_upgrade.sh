#!/usr/bin/env bash
# Only for the disposable Android 15 runner created by the Android workflow.
set -euo pipefail
[[ "${GITHUB_ACTIONS:-}" == true ]]
[[ "$(adb shell getprop ro.kernel.qemu | tr -d '\r')" == 1 ]]
package=io.github.l1nuxc.yoump3
pair="$RUNNER_TEMP/pair"
adb install -r -t "$pair/1.apk"
adb install -r -t app/build/outputs/apk/androidTest/debug/app-debug-androidTest.apk
# The extra APK is visible only to the debug app on this fresh emulator.
adb shell "run-as $package mkdir -p files/updates"
adb shell -T "run-as $package sh -c 'cat > files/updates/2.apk'" < "$pair/2.apk"
run_test() {
    adb shell am instrument -w -e upgrade 1 -e class "$package.UpgradeTest#$1" \
        "$package.test/androidx.test.runner.AndroidJUnitRunner" | tee "$RUNNER_TEMP/$1.log"
    grep -Fq 'OK (1 test)' "$RUNNER_TEMP/$1.log"
}
run_test beforeUpdate
adb install -r -t "$pair/2.apk"
run_test afterUpdate
