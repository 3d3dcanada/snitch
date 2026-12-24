# snitch

[![crates.io](https://img.shields.io/crates/v/snitch-tools?logo=rust&label=crates.io)](https://crates.io/crates/snitch-tools)
[![release](https://img.shields.io/github/v/release/3d3dcanada/snitch?logo=github)](https://github.com/3d3dcanada/snitch/releases/latest)
[![CI](https://github.com/3d3dcanada/snitch/actions/workflows/quality.yml/badge.svg)](https://github.com/3d3dcanada/snitch/actions/workflows/quality.yml)
[![MIT](https://img.shields.io/badge/licence-MIT-blue.svg)](LICENSE)

**Your photo is telling on you. Find out what, make it stop, or put your name on it instead.**

```
snitch      photo.jpg    what is this file telling people about you
no-comment  photo.jpg    make it stop
credit      photo.jpg    put your name on it, so it stays
```

Written in Rust. It runs on your machine and makes no network call of any kind.

This page describes the `main` branch. Folders, `--check`, and every format besides JPEG and PNG
came after release 0.2.0.

---

## snitch

A test photo from this repository:

```
$ snitch beach.jpg

beach.jpg  9,185 bytes  JPEG
  LOCATION IS IN THIS FILE
    place                48.85840, 2.29450  (where it was taken, written to the nearest 7 metres; EXIF)
    place                35 metres  (how high it was; EXIF)
    ...
    Anyone who downloads this can see where it was taken.
  ALSO IN THIS FILE
    name                 Sample Person  (the name of the person who took it; EXIF)
    serial number        SN-TEST-0001  (the serial number of the camera; EXIF)
    time                 2026:07:14 18:22:41  (when it was taken; EXIF)
    preview              3731 bytes  (a small copy of the picture, which can show what was cut out later; EXIF)
    ...
  Make it stop:  no-comment -- beach.jpg
```

One file often holds more than one picture. A 3D photo has two, an HDR photo has a second layer, a
motion photo has a film behind it, and each can carry its own place and name. `snitch` reads all of
them, up to the last byte of the file.

`--json` gives the same report for scripts.

---

## no-comment

```
$ no-comment beach.jpg
  beach-clean.jpg  removed 7,397 bytes of metadata  pixels byte-identical
    out: place, name, serial number, time, preview, camera, software, description
```

The original is not touched. A folder works too, and gives a clean folder beside it:

```
$ no-comment holiday
  holiday/letter.pdf  COULD NOT BE CHECKED: SNITCH reads PDF files and cannot clean them
  holiday-clean/phone.mov  metadata overwritten, same size  pixels byte-identical
    out: place, name, time, camera, software
    note: the encoder left a line in the video stream itself, and it stays: "x264 - core 164 r3108 ...
  holiday-clean/photo.heic  metadata overwritten, same size  pixels byte-identical
    out: place, name, serial number, time, preview, camera, software, other fields
  holiday-clean/stereo.mpo  removed 596 bytes of metadata  pixels byte-identical
    out: place, name, serial number, time, camera, software
    note: the second picture is another view of the same scene. It was read too

  4 files: 3 cleaned, 1 could not be checked.
```

**Three Honest Answers.** Every finished file is read again to the last byte, by code that shares
no cleaning step with the code that wrote it. Then it says one of three things:

1. Clean.
2. Clean, with a note: something was kept, and why.
3. Could not be checked. Nothing is written, and nothing is called clean.

**The Picture Does Not Change.** Nothing is decoded and encoded again. The compressed picture data
has the same SHA-256 before and after, or the file is refused. The rotation stays, and so does the
colour profile.

| Format | Reads | Cleans | Good To Know |
| --- | --- | --- | --- |
| JPEG, MPO, Ultra HDR, motion photos | yes | yes | second views and HDR layers stay, cleaned. The film of a motion photo goes |
| PNG, APNG | yes | yes | what an old crop left behind the picture goes too |
| WebP, GIF, TIFF | yes | yes | animations and pages stay |
| HEIC, AVIF | yes | yes | same file size: the data is overwritten. Thumbnails and depth maps go |
| MP4, MOV | yes | yes | same file size. Films in fragments are refused |
| SVG | yes | yes | scripts and links to the web stay, and are named in a note |
| PDF | main fields | **no** | always "could not be checked" |
| Camera raw, and the rest | no | no | "could not be checked" |

| Option | Does |
| --- | --- |
| `--dry-run` | say what would go, and write nothing |
| `--out OUT` | write to another file or folder |
| `--in-place` | replace each file with its clean version, in one step |
| `--rename` | plain names for the copies, because `IMG_20260714_182241.jpg` is a date too |
| `--single` | the main picture only: no HDR layer, no second view |
| `--no-profile` | take the colour profile out too. Colours can shift |
| `--keep-dates` | give the copy the file date of the original. Without it, the date is now |
| `--keep-ai-label` | keep a plain "made with AI" label |

Files are written under another name and moved into place when they are finished. Nothing is
replaced without `--force` or `--in-place`. Links are not followed. A file over 1 GB is refused.

---

## Check Before You Post

```
$ no-comment --check holiday
```

This only reads. It names the kind of data and leaves the value out, because logs get shared. The
exit code is the answer:

| Code | Means |
| --- | --- |
| 0 | all clean |
| 1 | private data was found, or something failed |
| 2 | a mistake in the command |
| 3 | a file could not be checked |

`--allow software,camera` lets kinds pass. `--json` gives one report with a fixed shape and a
`schema` number that changes when the shape does.

- [examples/pre-commit](examples/pre-commit) is a git hook that looks at what is staged.
- [examples/github-action.yml](examples/github-action.yml) checks every pull request.

---

## credit

```
$ credit shot.jpg \
    --creator "Jane Doe" \
    --credit "Doe Studio" \
    --copyright "© 2026 Doe Studio" \
    --licence cc-by-nc \
    --url https://example.com \
    --contact hello@example.com \
    --stamp "Doe Studio" --stamp-sub "example.com" --logo logo.png \
    --sign --digital-source camera
```

Writes the IPTC Core and XMP fields that picture desks and Google actually read: Creator, Credit,
CopyrightNotice, UsageTerms, WebStatement, LicensorName, LicensorURL, keywords.

**Strips GPS by default**, because a credit line should not come with your home address. Pass
`--keep-gps` if you want it.

- `--stamp` burns a visible mark into the pixels. **That is the only layer that survives
  screenshots**, though a platform can still crop or soften it. Stamping currently supports JPEG
  and PNG; it preserves existing PNG transparency.
- `--sign --digital-source camera` adds a development-grade self-signed C2PA Content Credential
  and requires an explicit source type so it never guesses camera versus AI provenance. It does
  not add a current CAWG identity assertion. LinkedIn documents inbound C2PA display, but rollout
  and untrusted self-signed handling remain unverified here.
- `--verify` checks an existing credential instead of writing anything.

Metadata-only credit has been exercised on JPEG, PNG, WebP, TIFF, and HEIC. Exact namespaces vary
by container and ExifTool support. Stamping is deliberately refused for WebP, TIFF, and HEIC rather
than writing a different format under the old extension.

`credit` needs ExifTool. If a second picture in the file still says where it was taken, it writes
nothing and tells you to run `no-comment` first.

Licence presets: `cc-by`, `cc-by-sa`, `cc-by-nd`, `cc-by-nc`, `cc-by-nc-sa`, `cc-by-nc-nd`, `cc0`,
`arr`.

---

## What Survives An Upload

```
$ snitch --platforms

                 Visible stamp   C2PA Credentials   IPTC / XMP   EXIF
  LinkedIn       ? keeps         D partial           ? unknown    ? unknown
  Instagram      ? keeps         D partial           D partial    ? unknown
  Facebook       ? keeps         D partial           D partial    ? unknown
  X / Twitter    ? keeps         ? unknown           ? unknown    D STRIPS
  Reddit         ? keeps         ? unknown           ? unknown    D partial
  Printables     ? keeps         ? unknown           ? unknown    ? unknown
  Google Images  ? keeps         D partial           D reads      ? unknown
```

`D` means the platform documents the behaviour. `C` means independent upload/download tests
corroborate it. `?` means it is an explicitly unverified expectation, not a fact.

**Pixels are the only broadly portable layer.** LinkedIn documents C2PA display, but the rollout is
gradual and its handling of this tool's untrusted self-signed credentials has not been live-tested.
If credit matters, put it in the pixels and test your exact upload route.

`--notes` gives each cell's evidence class, limitation, and source URL. `--check` gives a repeatable
before/upload/download/after procedure. Platform behaviour can differ by feed, story, ad, message,
client, account, and file type, so corrections should include that context.

---

## Or Use ExifTool

[ExifTool](https://exiftool.org) is the best reader of metadata there is, and `credit` is built on
it. It knows far more tags and far more formats, camera raw files among them. If you want to read
or edit single fields, use it.

For making a photo safe to post, this is what both did with the test files in `tests/samples`,
measured on 2026-12-24 with ExifTool 12.76 and
`exiftool -all= -tagsfromfile @ -Orientation -icc_profile`:

| File | ExifTool | no-comment |
| --- | --- | --- |
| JPEG, WebP, PNG, AVIF | clean | clean |
| 3D photo, HDR photo | clean, and the second view or HDR layer is gone | clean, and both stay |
| HEIC | the thumbnail stays | clean |
| Cropped PNG with the old picture behind it | the old picture goes. 38 bytes hidden behind the compressed data stay | clean |
| GIF with 9 bytes after the end | the 9 bytes stay | clean |
| TIFF | name, camera and software stay, and it warns you | clean |
| MP4, MOV | filming times stay, and in one file the route in a subtitle track | clean, with a note |
| SVG | cannot write it | clean |
| PDF | edits it, and warns that the edit can be undone | refuses |

These are small made-up files, so your own can differ, and ExifTool has options for some of these
rows. The judge was the reader in `snitch`. The difference is the second look: `no-comment` reads its
own result and does not call it clean when it is not.

---

## Install

Binaries for Linux, macOS and Windows are on the
[releases page](https://github.com/3d3dcanada/snitch/releases). Or, with a Rust toolchain:

```bash
cargo install snitch-tools                                      # the last release
cargo install --git https://github.com/3d3dcanada/snitch        # what is on main
```

`snitch` and `no-comment` need nothing else. When ExifTool is there, `snitch` asks it for a second
opinion. `credit` needs it:

```bash
sudo apt install libimage-exiftool-perl     # Debian, Ubuntu
brew install exiftool                       # macOS
choco install exiftool                      # Windows
```

Signing and full C2PA validation also need [c2patool](https://github.com/contentauth/c2pa-rs):
`cargo install c2patool`. Without it, `snitch` says that validation is not available. It does not
say that no credential exists.

`credit --stamp` needs a font. If it cannot find one, pass `--font /path/to/font.ttf`.

---

## What These Tools Will Not Claim

**`no-comment` does not remove invisible watermarks.** Marks such as Google SynthID are part of the
picture itself, and are made to live through cropping and saving again. A 2025
[SynthID-Image evaluation](https://arxiv.org/abs/2510.09263) reported 99.72% true-positive
detection at 0.1% false positives for its external SynthID-O variant at its preferred resolution,
aggregated across the study's worst transformation settings. This tool takes out metadata, and that
is all it says it takes out.

**It is a privacy tool, and not a way to pass AI pictures off as photos.** A "made with AI" label is
metadata, and the prompt beside it can be private, so both go with the rest. The tool always says
when that happened. Say it yourself where you post, or keep the label with `--keep-ai-label`
(JPEG, PNG, WebP).

**It does not look at the picture.** A street sign, a face or a reflection stays. So can text that
somebody hid inside the picture data itself. In JPEG, PNG and GIF the compressed data is followed to
its end, so bytes that belong to no part of the picture are noticed. In the other formats that data
is only checked from the outside.

**A self-signed credential does not prove who signed it.** The certificate made on first use gives a
readable, tamper-evident development credential. It is not on the C2PA trust list and is not a
current CAWG identity assertion, so a validator that checks identity reports the signer as unknown.

**Metadata does not create copyright.** You hold copyright whether or not a file says so. Metadata
shows authorship, carries your licence terms, and gives an honest person a way to credit you.

---

## MCP Server

The same tools for an AI assistant, over a local stdio MCP server. `snitch-mcp` is installed
alongside the other three.

| Tool | Does |
| --- | --- |
| `snitch_inspect` | Everything a file is saying, in every picture inside it, with a verdict |
| `snitch_strip_metadata` | Takes the private data out into a new file. The same formats and the same second reading as `no-comment` |
| `snitch_add_credit` | Writes IPTC and XMP credit into a copy. Drops the place unless you ask it not to |
| `snitch_verify_c2pa` | Presence, asset-binding integrity and signer trust, as three separate answers |
| `snitch_clean_text` | Finds and removes invisible tracking characters. Never touches ZWJ or ZWNJ |

Nothing is edited in place and no tool returns file bytes.

### Setup

Every host below takes the same block. Use the absolute path to `snitch-mcp`, which
`which snitch-mcp` will tell you.

**Claude Code** ([docs](https://code.claude.com/docs/en/mcp)), in `.mcp.json`:

```json
{
  "mcpServers": {
    "snitch": {
      "type": "stdio",
      "command": "/absolute/path/to/snitch-mcp"
    }
  }
}
```

or in one line:

```bash
claude mcp add --transport stdio snitch -- /absolute/path/to/snitch-mcp
```

**Claude Desktop** ([docs](https://modelcontextprotocol.io/docs/develop/connect-local-servers)), in
`~/Library/Application Support/Claude/claude_desktop_config.json` on macOS or
`%APPDATA%\Claude\claude_desktop_config.json` on Windows:

```json
{
  "mcpServers": {
    "snitch": {
      "command": "/absolute/path/to/snitch-mcp"
    }
  }
}
```

**Cursor** ([docs](https://cursor.com/docs/context/mcp)), in `.cursor/mcp.json` for one project or
`~/.cursor/mcp.json` for all of them. Same block as Claude Desktop.

**Google Antigravity** ([docs](https://antigravity.google/docs/ide/mcp/)), in
`~/.gemini/config/mcp_config.json` globally or `.agents/mcp_config.json` in a workspace. Same block
again. In the IDE: the `…` menu at the top of the agent panel, MCP Servers, Manage MCP Servers,
View raw config.

---

## How It Is Built

| | |
| --- | --- |
| Source | 15,197 lines, 2,872 more in tests |
| Tests | 121 |
| Direct dependencies | **7** |
| Whole dependency tree, on Linux | 45 crates |
| `async` / `tokio` anywhere in the tree | **0** |
| All four binaries, Linux | **5.8 MB** |
| `snitch-mcp` resident, idle | **2.6 MB** |

There is no async runtime, no web framework and no CLI framework. The reader and the cleaner are two
separate halves, so that a mistake in one is caught by the other. Two obvious dependencies were
measured and refused, and the numbers are in `Cargo.toml`.

```bash
cargo test
cargo clippy --all-targets
scripts/verify-parity.sh      # against the Python this was ported from
```

`cargo test` also damages every sample file in 150 random ways each. No damaged file may crash the
tools, and cleaning twice has to change nothing. `SNITCH_ROUNDS=4000 cargo test --release --test
damage` does more of it. The sample files are made by `tests/samples/make.py`. None is a real
person's photo.

`legacy/python/` holds the first version. The keys it wrote in JSON, the clean files, the exit codes
and everything `credit` does are still compared with it byte for byte. What changed on purpose is
listed in `scripts/verify-parity.sh`.

---

Built by [3D3D](https://3d3d.ca). MIT licensed. Issues and corrections are welcome, most of all on
the platform table, and on any file that `no-comment` calls clean and is not.
