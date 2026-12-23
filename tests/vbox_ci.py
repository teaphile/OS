#!/usr/bin/env python3
"""Boot an ISO in real VirtualBox and take screenshots. Usage: vbox_ci.py ISO OUTDIR NAME [key=value VBoxManage modifyvm options]...
install=yes adds an 8 GB disk, installs through the Settings window and restarts into the disk.
Runs on a machine with VirtualBox installed (see .github/workflows/virtualbox.yml)."""
import subprocess, sys, time, os
iso, out, name, *opts = sys.argv[1:]; os.makedirs(out, exist_ok=True)
def vb(*a, ok=True):
    r = subprocess.run(["VBoxManage", *a], capture_output=True, text=True)
    if ok and r.returncode: print("VBoxManage", *a, "\n", r.stderr[-1500:]); sys.exit(1)
    return r.stdout
def shot(n): vb("controlvm", name, "screenshotpng", f"{out}/{name}-{n}.png", ok=False)
def keys(*codes):
    vb("controlvm", name, "keyboardputscancode", *codes); time.sleep(0.4)
# The same defaults the VirtualBox window gives a new "Other Linux (64-bit)" machine, then the options under test.
o = {"memory": "1024", "vram": "16", "cpus": "1", "ioapic": "on", "graphicscontroller": "vmsvga", "nic1": "nat", "nictype1": "82540EM", "audio-driver": "null", "audio-controller": "ac97", "audio-enabled": "on", "mouse": "ps2", "usbohci": "on", "firmware": "bios", "boot1": "dvd"}
o.update(x.split("=", 1) for x in opts); inst = o.pop("install", None); port = o.pop("storage", "ide")
vb("createvm", "--name", name, "--ostype", "Linux_64", "--register"); vb("modifyvm", name, *[y for k, v in o.items() for y in (f"--{k}", v)])
vb("modifyvm", name, "--uart1", "0x3F8", "4", "--uartmode1", "file", os.path.abspath(f"{out}/{name}.serial.log"))
vb("storagectl", name, "--name", "IDE", "--add", "ide"); vb("storageattach", name, "--storagectl", "IDE", "--port", "1", "--device", "0", "--type", "dvddrive", "--medium", iso)
if inst:
    disk = os.path.abspath(f"{name}.vdi"); vb("createmedium", "disk", "--filename", disk, "--size", "8192"); vb("storagectl", name, "--name", "SATA", "--add", "sata", "--portcount", "1"); vb("storageattach", name, "--storagectl", "SATA", "--port", "0", "--device", "0", "--type", "hdd", "--medium", disk); vb("modifyvm", name, "--boot2", "disk")
vb("startvm", name, "--type", "headless"); time.sleep(10); shot("a10s"); time.sleep(32); shot("b40s")
keys("e0", "5b", "e0", "db"); time.sleep(3); shot("c-launcher")
keys("14", "94"); keys("12", "92"); keys("13", "93"); keys("32", "b2"); time.sleep(2); keys("1c", "9c"); time.sleep(5); shot("d-terminal")
def text(t): vb("controlvm", name, "keyboardputstring", t); time.sleep(1.5)
def enter(): keys("1c", "9c"); time.sleep(1)
if inst:
    keys("e0", "5b", "e0", "db"); time.sleep(3); text("install"); time.sleep(2); enter(); time.sleep(5); keys("e0", "5b", "21", "a1", "e0", "db"); time.sleep(2); shot("e-install-page")
    text("Penguin7"); enter(); text("Penguin7"); enter(); shot("f-confirm"); enter(); time.sleep(6); shot("g-progress"); time.sleep(60); shot("h-done")
    keys("e0", "5b", "10", "90", "e0", "db"); time.sleep(2); keys("e0", "5b", "e0", "db"); time.sleep(3); text("ter"); time.sleep(2); enter(); time.sleep(4); text("osctl reboot"); enter(); time.sleep(60); shot("i-from-disk")
    keys("e0", "5b", "01", "81", "e0", "db"); time.sleep(4); text("Penguin7"); shot("j-lock"); enter(); time.sleep(4); shot("k-unlocked"); vb("storageattach", name, "--storagectl", "IDE", "--port", "1", "--device", "0", "--medium", "emptydrive", ok=False)
info = vb("showvminfo", name, "--machinereadable"); print([l for l in info.splitlines() if l.startswith(("VMState=", "VideoMode"))])
log = os.path.join(next(l.split("=", 1)[1].strip('"') for l in info.splitlines() if l.startswith("LogFldr")), "VBox.log")
subprocess.run(["cp", log, f"{out}/{name}.vbox.log"]); vb("controlvm", name, "poweroff", ok=False); time.sleep(3); vb("unregistervm", name, "--delete", ok=False)
