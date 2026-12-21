# Keybindings

RustCraft mirrors the VS Code (Windows/Linux) editor chords where the platform
allows it. Status: ✅ implemented, 🟡 planned, ➖ not applicable yet.

## Multi-cursor

| Action | VS Code | RustCraft |
|---|---|---|
| Insert cursor with mouse | `Alt+Click` | 🟡 |
| Insert cursor below / above | `Ctrl+Alt+Down` / `Ctrl+Alt+Up` | 🟡 |
| Add selection to next find match | `Ctrl+D` | 🟡 |
| Select all occurrences of selection | `Ctrl+Shift+L` | 🟡 |
| Select all occurrences of word | `Ctrl+F2` | 🟡 |
| Column (box) selection | `Shift+Alt+Down/Up`, `Shift+Alt+Click` | 🟡 |
| Expand / shrink selection | `Shift+Alt+Right` / `Shift+Alt+Left` | 🟡 |
| Undo last cursor operation | `Ctrl+U` | 🟡 |
| Back to single cursor | `Escape` | 🟡 |

## Editing

| Action | VS Code | RustCraft |
|---|---|---|
| Save | `Ctrl+S` | 🟡 (menu works) |
| Copy / cut / paste | `Ctrl+C` / `Ctrl+X` / `Ctrl+V` | ✅ |
| Undo / redo | `Ctrl+Z` / `Ctrl+Y` | ✅ |
| Select all | `Ctrl+A` | ✅ |
| Delete line | `Ctrl+Shift+K` | 🟡 |
| Move line up / down | `Alt+Up` / `Alt+Down` | 🟡 |
| Copy line up / down | `Shift+Alt+Up` / `Shift+Alt+Down` | 🟡 |
| Toggle line comment | `Ctrl+/` | 🟡 |
| Toggle block comment | `Shift+Alt+A` | 🟡 |
| Indent / outdent | `Tab` / `Shift+Tab` | ✅ / 🟡 |
| Insert line below / above | `Ctrl+Enter` / `Ctrl+Shift+Enter` | 🟡 |
| Word move | `Ctrl+Left` / `Ctrl+Right` | 🟡 |
| Word delete | `Ctrl+Backspace` / `Ctrl+Delete` | 🟡 |
| Go to line | `Ctrl+G` | 🟡 |
| Trim trailing whitespace | `Ctrl+K Ctrl+X` | 🟡 |

## Search

| Action | VS Code | RustCraft |
|---|---|---|
| Find | `Ctrl+F` | ✅ |
| Replace | `Ctrl+H` | ✅ (menu; chord 🟡) |
| Next / previous match | `F3` / `Shift+F3` | ✅ (Next/Prev buttons) |
| Find in files | `Ctrl+Shift+F` | 🟡 |

## Navigation and IDE

| Action | VS Code | RustCraft |
|---|---|---|
| Quick open file | `Ctrl+P` | 🟡 |
| Command palette | `Ctrl+Shift+P` | 🟡 |
| Go to definition | `F12` | 🟡 (needs rust-analyzer) |
| Find references | `Shift+F12` | 🟡 (needs rust-analyzer) |
| Toggle sidebar | `Ctrl+B` | ✅ (View menu) |
| Toggle terminal | `` Ctrl+` `` | 🟡 |
| Run | `F5` | ✅ (Run button/menu) |
| Toggle breakpoint | `F9` | ✅ |
| Build | `Ctrl+Shift+B` | ✅ (Build button/menu) |
| New project | `Ctrl+Shift+N` | ✅ (menu entry) |
| Open file | `Ctrl+O` | 🟡 (menu works) |

Notes:

- Slint delivers keyboard modifiers with pointer events, so `Alt+Click`
  multi-cursor is implementable in the RustCraft code view.
- Global IDE chords (save, open, build) are not yet registered as window-wide
  shortcuts; the menu and toolbar provide the same actions today.
