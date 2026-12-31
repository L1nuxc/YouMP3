"""Drive the Android 15 installer on the disposable CI emulator."""
import os
import re
import subprocess
import time
import xml.etree.ElementTree as ET


def shell(*args):
    return subprocess.check_output(["adb", "shell", *args], text=True, timeout=25).strip()


def tap(package, label):
    deadline = time.monotonic() + 50
    seen = []
    while time.monotonic() < deadline:
        time.sleep(1)
        dump = "/data/local/tmp/yoump3.xml"
        if "dumped" not in shell("uiautomator", "dump", dump):
            continue
        raw = shell("cat", dump)
        if "</hierarchy>" not in raw:
            continue
        tree = ET.fromstring(raw[:raw.index("</hierarchy>") + len("</hierarchy>")])
        seen = []
        for node in tree.iter("node"):
            owner = node.get("package")
            text = node.get("text") or node.get("content-desc") or ""
            if text:
                seen.append((owner, text[:60]))
            if owner != package or text.casefold() != label.casefold() or node.get("enabled") != "true":
                continue
            x, y, right, bottom = map(int, re.findall(r"-?\d+", node.get("bounds")))
            if right > x and bottom > y:
                print(f"{package} — {text}", flush=True)
                shell("input", "tap", str((x + right) // 2), str((y + bottom) // 2))
                return
    raise RuntimeError(f"Missing {label} in {package}, last screen: {seen}")


app = "io.github.l1nuxc.yoump3"
if os.getenv("GITHUB_ACTIONS") != "true" or shell("getprop", "ro.kernel.qemu") != "1":
    raise SystemExit("Requires the disposable CI emulator")
# The APK is staged locally. Avoid replacing it with the live release list.
shell("svc", "wifi", "disable")
shell("svc", "data", "disable")
try:
    shell("appops", "set", app, "REQUEST_INSTALL_PACKAGES", "allow")
    shell("am", "start", "-W", "-n", app + "/.MainActivity")
    tap(app, "Настройки")
    tap(app, "Установить")
    tap("com.android.packageinstaller", "Update")
    for _ in range(45):
        time.sleep(1)
        if re.search(r"\bversionCode=2\b", shell("dumpsys", "package", app)):
            print("System installer updated YouMP3 to 0.1.2")
            break
    else:
        raise RuntimeError("System installer did not update YouMP3")
finally:
    shell("appops", "set", app, "REQUEST_INSTALL_PACKAGES", "default")
    shell("svc", "wifi", "enable")
    shell("svc", "data", "enable")
