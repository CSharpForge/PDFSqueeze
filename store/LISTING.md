# Store listing draft: CSharpForge PDF Compressor

Draft for Partner Center, English (United States). Nothing here has been submitted. Each box is one field, ready to paste.

## Product name

```text
CSharpForge PDF Compressor
```

Suggested category: Utilities & tools

## Short description

```text
Makes PDFs smaller, right on your PC. Drop them in, choose a level, and get smaller copies. Your originals never change.
```

## Description

```text
Is a PDF too big to email or upload? Drop it on the window, choose a level and press Shrink.

THREE LEVELS
Best quality for printing, Balanced for screens and email, and Smallest when size matters most.

WORKS BEST ON SCANS AND PHOTOS
Pictures take up most of the space in large PDFs, so those shrink the most. PDFs that are mostly text barely change.

SAFE
Your originals never change: each result is a new file next to the original. Every new copy is read back and checked before it is saved. Password-protected, signed and damaged files are skipped, and you are told why.

PRIVATE
Everything happens on your PC. There are no accounts, ads or tracking, and the app doesn't connect to the internet.

Free and open source under the MIT license.
```

## What's new in this version

Leave blank: this is the app's first Store submission.

## Product features

One per box in Partner Center. The Store adds the bullets.

```text
Shrink many PDFs at once
Drag and drop files or whole folders, subfolders included
Three levels: Best quality, Balanced and Smallest
Shows the size before and after, and the total space saved
Selectable text stays sharp and searchable
Never changes your originals or replaces existing files
Checks every new copy before saving it
Cancel at any time and keep the files that are done
Works offline, with no ads, accounts or tracking
```

## Keywords

One per box. Customers don't see these.

```text
shrink pdf
offline pdf
reduce PDF size
compress PDF file
PDF compressor
```

## Privacy policy URL

```text
https://github.com/CSharpForge/PDFSqueeze/blob/main/PRIVACY.md
```

## Support contact

```text
https://github.com/CSharpForge/PDFSqueeze/issues
```

## Submission options: why the app needs runFullTrust

```text
This is a classic Windows desktop app (Rust, Win32), packaged as MSIX. It needs runFullTrust because it runs as a normal full-trust desktop process that reads the PDFs the user drops on it and saves smaller copies next to them. It runs with the user's own rights, never asks for administrator rights, installs no services or drivers, and does not connect to the internet.
```

## Notes for certification

```text
No sign-in is needed. To test: start the app, drop a PDF with pictures or scanned pages on the window, and press Shrink. The smaller copy, ending in "-small.pdf", appears next to the original.
```

## Screenshots and logo

In `store/screenshots`, taken from the real app on Windows by the CI workflow. Captions:

1. `1-finished.png`: Every file shows its size before and after
2. `2-files.png`: Drop in PDFs or folders and choose a level
3. `3-working.png`: Follow the progress, and cancel at any time
4. `4-dark.png`: Follows your light or dark Windows theme

1:1 app tile icon (300 x 300): `store/app-tile-300.png`

## The other pages in Partner Center

- **Pricing and availability:** all markets, public, free, no trial.
- **Properties:** Utilities & tools. It doesn't collect or send personal information; the privacy policy
  is still required for desktop apps. No special hardware.
- **Age ratings:** a utility with no violence, sexual content, bad language, drugs, gambling, purchases,
  user interaction, location sharing or web access. Read each question before you answer.
- **Packages:** the `.msix` from the **Publish to Microsoft Store** workflow run.

## First submission, step by step

1. Merge the pull request, download the release and try it on a Windows PC.
2. In [Partner Center](https://aka.ms/submitwindowsapp), choose **New product** > **MSIX or PWA app** and reserve **CSharpForge PDF Compressor**.
   An unused reservation ends after three months.
3. Copy the values under **Product identity** to the `STORE_*` repository variables (see the README).
4. Run the **Publish to Microsoft Store** workflow with the released version, and download the package it keeps.
5. Start a submission, fill in the pages from this file and upload the package.
6. Check everything, then press **Submit for certification**. It can take up to three business days.
