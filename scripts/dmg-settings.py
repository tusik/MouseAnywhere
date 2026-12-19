"""Finder settings read by dmgbuild without launching Finder on CI."""

app = defines["app"]
format = "UDZO"
files = [app]
symlinks = {"Applications": "/Applications"}
# Hiding extensions via SetFile adds FinderInfo to the signed bundle.
icon = app + "/Contents/Resources/MouseAnywhere.icns"
background = defines["artwork"] + "/background.png"
window_rect = ((180, 140), (620, 360))
icon_size = 112
text_size = 14
icon_locations = {"MouseAnywhere.app": (144, 154), "Applications": (476, 154)}
