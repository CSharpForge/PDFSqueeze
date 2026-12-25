# PDF Compressor

Makes PDFs smaller on your own PC. No account and no internet connection: your files never leave the computer.

Drop PDFs or folders on the window, choose a level and press **Shrink**. You can cancel at any time (Esc), and
files that were already done stay done.

There is also a command-line version:

```
pdfsqueeze-cli [--level best|balanced|smallest] [--out <folder>] <file.pdf>...
```

Each result is saved as a new file, `report-small.pdf`. The original is never changed, and no existing file is replaced.

| Level | Images | JPEG quality |
|---|---|---|
| Best quality (`best`) | 225 dpi | 85 |
| Balanced (`balanced`), the default | 150 dpi | 72 |
| Smallest (`smallest`) | 100 dpi | 50 |

## What it does

- Brings images down to the size they are shown at, and saves them as JPEG when that is clearly smaller
- Packs everything else tighter without changing it, and keeps repeated images once
- Keeps drawings and screenshots exact, because JPEG would blur them
- Reads each result back and checks every page's content before saving it

Scans and photos shrink a lot. PDFs that are mostly text barely change.

## What it leaves alone

- Password-protected, digitally signed and damaged files are skipped, with the reason
- Images in print colours (CMYK), palettes, JPEG 2000 and black-and-white fax formats keep their quality and size

## Build

Needs [Rust](https://www.rust-lang.org/tools/install).

```
cargo run --release
cargo test
```

`cargo run --example window -- <folder with PDFs> <folder for pictures>` uses the real window like a person would,
checks it and saves pictures of it.

Dropping files works on Windows, and on Linux under X11. On Wayland, give the files on the command line instead:
`pdfsqueeze file.pdf`.

- `src/engine.rs`: the steps, safety checks and saving
- `src/placement.rs`: how large each image is shown
- `src/images.rs`: re-encoding one image
- `src/output.rs`: naming and writing the new file
- `src/app.rs`, `ui/app.slint`: the app and its window
- `src/bin/pdfsqueeze-cli.rs`: the command line

## Releases

Every push to `main` that changes the app (not just documents or workflows) is tested, built, given the next
version number and published on the [Releases](../../releases) page. If something fails, nothing is released.
For a bigger step, run the **Release** workflow from the Actions tab and pick `minor` or `major`. When the
Store is set up, each release also leaves a draft submission in Partner Center.

If Windows says `VCRUNTIME140.dll` is missing, install Microsoft's
[Visual C++ Redistributable (x64)](https://aka.ms/vs/17/release/vc_redist.x64.exe). The Store version brings its own.

## Microsoft Store

`.github/workflows/store.yml` packages the app as an MSIX. The Store signs it. It does nothing until
these repository variables are set (Partner Center > your app > Product identity):

- `STORE_IDENTITY_NAME`, `STORE_PUBLISHER`, `STORE_PUBLISHER_DISPLAY_NAME`, `STORE_DISPLAY_NAME`
- `STORE_PRODUCT_ID`: only after the first submission, which has to be made by hand

Submitting also needs these secrets: `AZURE_AD_TENANT_ID`, `AZURE_AD_APPLICATION_CLIENT_ID`,
`AZURE_AD_APPLICATION_SECRET`, `SELLER_ID`.

## License

[MIT](LICENSE). The window is made with [Slint](https://slint.dev), used under its royalty-free license.
The licenses of all included libraries are in [THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt); after changing
dependencies, update it with `python3 scripts/notices.py`.

[![Made with Slint](https://raw.githubusercontent.com/slint-ui/slint/master/logo/MadeWithSlint-logo-light.svg)](https://slint.dev)
