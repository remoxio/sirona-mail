# PDFium (bundled)

PDF attachments are shown with PDFium, Chromium's PDF engine, through remoxio-shared's
file-viewer. It is not in git: fetch it once after cloning, and again after an update.

- Linux, macOS: `vendor/pdfium/fetch.sh` (needs `curl`, `tar`)
- Windows: `vendor\pdfium\fetch.bat`

They download the unmodified builds of https://github.com/bblanchon/pdfium-binaries
into `vendor/pdfium/<os>-<arch>`, checked against `SHA256SUMS`, with their `LICENSE`
(MIT) and `licenses/` (PDFium's BSD-3-Clause and its libraries'). Releases ship them in
`pdfium/` beside the program (`packaging/linux/package.sh`). Without PDFium, PDFs open in
the system's app. Keep the version the same as Spark Commander's `vendor/pdfium`.
