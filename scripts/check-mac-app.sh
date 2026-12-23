#!/bin/sh
# Checks a built dist/Kaye.app the way someone would use it: a double-clicked project opens, a
# second file reaches the Kaye that's already open, and Quit closes it but asks first when
# there's unsaved work. It writes to Kaye's real settings, so it only runs on GitHub's Macs.
set -eu

cd "$(dirname "$0")/.."
if [ -z "${GITHUB_ACTIONS:-}" ]; then
    echo "This would use your own Kaye settings, so it only runs on GitHub."
    exit 1
fi

app="$PWD/dist/Kaye.app"
program="$app/Contents/MacOS/kaye"
recent="$HOME/Library/Application Support/Kaye/recent.json"
check="$PWD/dist/check"
rm -rf "$check"
mkdir -p "$check"

# On GitHub, a line like this is shown on the run's page.
fail() {
    screencapture -x "$check/failed.png" || true
    echo "::error title=Kaye.app::$1"
    exit 1
}
# Waits up to 30 seconds for a command to succeed.
wait_for() {
    tries=0
    until "$@" > /dev/null 2>&1; do
        tries=$((tries + 1))
        [ "$tries" -lt 60 ] || return 1
        sleep 0.5
    done
}
running() { pgrep -f "$program"; }
gone() { ! running; }
# Kaye says no to macOS here and closes by itself, which osascript counts as an error.
quit() { osascript -e 'tell application id "io.github.toorium.kaye" to quit' || true; }

[ "$(lipo -archs "$program" | tr ' ' '\n' | sort | xargs)" = "arm64 x86_64" ] || fail "The app isn't for both kinds of Mac"

cat > "$check/Double Clicked.kaye" <<'PROJECT'
{"kaye_project":2,
 "scene":{"parts":[],"bones":[],"rigs":[],"part_order":[],"skinned_order":[],"free_order":[],"modifiers":[]},
 "animation":{"tracks":{},"start":0,"end":60,"fps":30.0,"looping":true,"smoothing":"None","default_easing":{"style":"Bezier","direction":"InOut","handles":[0.25,0.1,0.25,1.0],"handle_type":"Auto"}},
 "view":{"frame":0.0,"target":[0.0,0.0,0.0],"yaw":0.0,"pitch":0.0,"dist":10.0,"ortho":false,"floor_y":0.0,"camera":null,"preview":false,"through":false}}
PROJECT
cp samples/R6Rig.rbxm "$check/Second File.rbxm"

/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -f "$app"
open "$check/Double Clicked.kaye"
wait_for running || fail "Double-clicking a project didn't start Kaye"
wait_for grep -q "Double Clicked.kaye" "$recent" || fail "Kaye started, but didn't open the project it was started with"
sleep 3
screencapture -x "$check/opened.png" || true
quit
wait_for gone || fail "Quit didn't close Kaye with nothing to save"
echo "A double-clicked project opens, and Quit closes Kaye"

open "$check/Double Clicked.kaye"
wait_for running || fail "Kaye didn't start again"
sleep 5
open -a "$app" "$check/Second File.rbxm"
wait_for grep -q "Second File.rbxm" "$recent" || fail "A file opened while Kaye was running didn't reach it"
[ "$(running | wc -l | tr -d ' ')" = 1 ] || fail "Opening a second file started a second Kaye"
sleep 2
quit
sleep 5
running > /dev/null || fail "Quit closed Kaye without asking about unsaved work"
screencapture -x "$check/asking.png" || true
echo "A second file reaches the open Kaye, and Quit asks about unsaved work"
pkill -f "$program"
