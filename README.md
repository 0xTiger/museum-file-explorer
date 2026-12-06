# museum-file-explorer

Walk through your filesystem as a 3D museum: folders are rooms, files are books.

![A hallway with doorways labelled Documents/, Music/ and Videos/, and a bookshelf of files](docs/screenshot.png)

## Install

**MacOS - Homebrew**

```sh
brew install 0xTiger/tap/museum-file-explorer
```

**Debian/Ubuntu**

Download the `.deb` from the [latest release](https://github.com/0xTiger/museum-file-explorer/releases/latest), then:

```sh
sudo apt install ./museum-file-explorer_*.deb
```

**Windows**

Download `museum-file-explorer-x86_64-pc-windows-msvc.zip` from the [latest release](https://github.com/0xTiger/museum-file-explorer/releases/latest), extract it and run `museum-file-explorer.exe`.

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

Starts in `DIRECTORY`, or the current directory if none is given. It is read-only: nothing on disk is ever changed.

Click to capture the mouse, then walk with `WASD` through doorways to enter folders and press `E` to read a book. Press `H` for the full list of controls.
