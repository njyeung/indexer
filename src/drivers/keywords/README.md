# keywords driver

Picks the 10 phrases that best describe a document and stores them in
`keywords(content_id, rank, keyword, score)`. English only. It reads:

- plain text and Markdown
- HTML
- PDF
- Word (.docx) and PowerPoint (.pptx), including footnotes and speaker notes
- OpenDocument text and presentations (.odt, .odp)
- EPUB

It works like [KeyBERT](https://github.com/MaartenGr/KeyBERT): it embeds the document and each
candidate phrase with `all-MiniLM-L6-v2`, then picks the phrases closest to the document, using MMR
so they aren't all rewordings of one idea. It uses ONNX Runtime and the 8-bit model rather than
torch, so each run peaks at about 180 MB, and four at once fit in the service's `MemoryMax=1G`.

## Deploying

The only thing the host needs is [uv](https://docs.astral.sh/uv/), either on `PATH` or in
`~/.local/bin`, where uv's installer puts it.

The file is a shell script that Python also reads. The shell part answers `describe` itself and
hands every other command to `uv run --script --locked`. The first `init` then installs Python and
the dependencies pinned in `keywords.lock`, and downloads the model (about 23 MB, checked against
pinned SHA-256s). From nothing, that took 12 seconds of `init`'s 60. If it runs out of time, the next
start carries on from what's cached. `run` never touches the network.

To do the install ahead of time, run `setup` as the user the indexer runs as:

```sh
/usr/local/libexec/indexer/drivers/keywords setup
```

| What | Where |
|---|---|
| Python | `~/.local/share/uv/python` (or `$UV_PYTHON_INSTALL_DIR`) |
| Packages | `~/.cache/uv` (or `$UV_CACHE_DIR`) |
| Model | `~/.cache/indexer-keywords/<key>/` (or `$KEYWORDS_MODEL_DIR/<key>/`) |

## Changing it

- **Dependencies:** edit the `# /// script` block, then run `uv lock --script keywords.py` and
  rebuild. Because of `--locked`, the script refuses to run against a lock that doesn't match its
  dependencies. To pick up security fixes in the parsers (pypdf above all), run
  `uv lock --script keywords.py --upgrade`.
- **Formats:** a new format needs an entry in both `EXTRACTORS` and the list `describe` prints at
  the top of the file.

Office, OpenDocument and EPUB files are zips. Everything decompressed from one file counts against
a 128 MiB budget, so a zip bomb fails instead of exhausting memory. Their XML is parsed with any
DOCTYPE refused, which rules out entity-expansion attacks.
