# Themes

RustCraft has an editable color theme, similar to customizing colors in VS Code.
The theme lives in `theme.toml` in the RustCraft configuration directory. It is
written with all defaults on first launch:

- Windows: `%APPDATA%\rustcraft\RustCraft\theme.toml`
- Linux: `~/.config/rustcraft/theme.toml`
- macOS: `~/Library/Application Support/dev.rustcraft.RustCraft/theme.toml`

Edit any subset of the colors, then choose **View > Reload Theme** in the IDE.
Every key is optional - missing keys keep their default. Colors use `#rrggbb`;
invalid values fall back to the default color and are reported in the status bar.

## Default theme

```toml
[ui]
background = "#1b1c20"
panel = "#24262b"
panel_alt = "#1f2126"
border = "#34373e"
hover = "#2e3138"
selection = "#333a4a"
text = "#d7dae0"
text_muted = "#8b909b"
text_faint = "#626771"
accent = "#e8a33d"
accent_soft = "#3d3222"
success = "#6fbf73"
warning = "#e0b34d"
error = "#e5534b"
info = "#58a6d6"
overlay = "#121317"

[syntax]
comment = "#6a707c"
keyword = "#e8a33d"
type_name = "#56c4c4"
function = "#7fb4e8"
macro_name = "#d98fd8"
string = "#a8c97f"
number = "#e0b34d"
lifetime = "#c98f5a"
attribute = "#9a8fd8"
operator = "#b8bcc6"
punctuation = "#8b909b"
identifier = "#d7dae0"
```

## Example: a cooler variant

```toml
[ui]
accent = "#58a6d6"

[syntax]
keyword = "#58a6d6"
string = "#8fd6a8"
```
