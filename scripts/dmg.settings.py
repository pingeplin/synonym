# dmgbuild settings for the installer window: the app on the left, the tilde arrow, and the
# Applications shortcut on the right. The icon positions suit dmgbuild's default 640x280
# window and 128pt icons, which dmg-background.tiff (scripts/make-dmg-background.swift) is
# drawn for. The volume icon is the app icon, so the mounted image looks like Synonym.
import os.path

app = defines["app"]

format = "ULMO"
files = [app]
symlinks = {"Applications": "/Applications"}
background = defines["background"]
icon = defines["icon"]
icon_locations = {os.path.basename(app): (140, 120), "Applications": (500, 120)}
