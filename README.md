# museum-file-explorer

Walk through your filesystem as a 3D museum: folders are rooms, files are books, images are framed pictures on the walls.

![A hallway with doorways labelled Documents/, Music/ and Videos/, and a bookshelf of files](docs/screenshot.png)

## Install

**MacOS - Homebrew**

```sh
brew install 0xTiger/tap/museum-file-explorer
```

**Debian/Ubuntu**

Download the `.deb` for [x86_64](https://github.com/0xTiger/museum-file-explorer/releases/latest/download/museum-file-explorer-linux-x86_64.deb) or [ARM64](https://github.com/0xTiger/museum-file-explorer/releases/latest/download/museum-file-explorer-linux-arm64.deb), then:

```sh
sudo apt install ./museum-file-explorer-linux-*.deb
```

**Windows**

Download [museum-file-explorer-windows.zip](https://github.com/0xTiger/museum-file-explorer/releases/latest/download/museum-file-explorer-windows.zip), extract it and run `museum-file-explorer.exe`.

**MacOS/Linux - From tarball**

Download the tarball for your platform from the [latest release](https://github.com/0xTiger/museum-file-explorer/releases/latest), extract it and run `museum-file-explorer`.

The MacOS binary is not signed. If Gatekeeper blocks it:

```sh
xattr -d com.apple.quarantine museum-file-explorer
```

**All platforms - From source**

Needs [Rust](https://rustup.rs); on Linux also `libasound2-dev` and `pkg-config`.

```sh
cargo install --git https://github.com/0xTiger/museum-file-explorer
```

## Usage

```sh
museum-file-explorer [DIRECTORY]
```

Starts in `DIRECTORY`, or the current directory if none is given. It is read-only: nothing on disk is ever changed, except its own config file.

Click to capture the mouse, then walk with `WASD` through doorways to enter folders and press `E` to read a book. Press `H` for the full list of controls.

Files that usually hold secrets (`.env`, `*.pem`, `*.key`, `id_rsa` and the like) are books clasped shut with a padlock; their contents are not read or shown until you open one and hold `E`.

PDFs are untidy stacks of paper on the shelves; `E` shows one a page at a time, and `[` and `]` turn the pages.

The root of the filesystem (`/`, or a drive such as `C:\` on Windows) is a grand rotunda: a round hall with a fountain in the middle under a steep coffered dome, and doorways all the way round. When it has enough folders for a second floor, the galleries stand on arcades of columns and arches, and two grand staircases come down from the first gallery towards the fountain.

On Linux, three system folders are halls of machinery rather than libraries:

- `/dev`: disks are cabinets with spinning platters, more and larger ones the more the disk holds; `console`, `tty`, `tty0` and `ptmx` are teletypes; `null` is a pit in the floor.
- `/boot`: each kernel image is an engine, and the one you booted is running.
- `/sys`: a boiler room, with gauges showing live temperatures, fan speeds and battery charge from the machine's sensors.

glTF models (`.gltf` and `.glb`) are shown as what they are, each standing on a plinth, scaled to fit. A folder with three or more of them is a sculpture hall: a square room with a floor of marble squares, the plinths (up to 100 of them) evenly spaced in a grid in the middle, and the bookcases round the walls. With fewer, or in a room that is special already (a repository's, say), up to 12 stand against the wall. Models over 64 MiB stay books.

Videos are tapes on the shelves; playing one needs [`ffmpeg`](https://ffmpeg.org) to be installed (and on the `PATH`).

## Config

Settings are kept in `config.toml`. The file is created the first time you toggle hidden files with `J`; you can also create it yourself. Press `H` to see its path and current contents, and `R` to reload it after editing.

```toml
exclude = ["~/secrets", "/mnt/backup"]
fov = 75
mouse_sensitivity = 1.0
show_hidden = false
vsync = true
```

| Key           | Default | Meaning |
| ------------- | ------- | ------- |
| `show_hidden` | `false` | Whether hidden files and folders (names starting with `.`) are shown. Toggling with `J` saves the new value here. |
| `exclude`     | `[]`    | Folders that are never read. Each shows as a locked door, like a folder you have no permission to read, and nothing inside it is read either. Paths must be absolute or start with `~` (your home directory); relative paths are ignored and wildcards are not supported. |
| `mouse_sensitivity` | `1.0` | How fast the mouse turns the view, as a multiple of the default: `2.0` is twice as fast, `0.5` half. Must be above 0. |
| `fov`         | `75`    | Vertical field of view in degrees, from 30 to 120. |
| `vsync`       | `true`  | Whether frames wait for the display's refresh. `false` uncaps the frame rate, which may tear. |

A value that is not valid is ignored, and the help (`H`) says which.

Comments in the file are lost when the app rewrites it.
