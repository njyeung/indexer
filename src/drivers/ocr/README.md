# ocr driver

Finds the text in images (screenshots, photos of signs and whiteboards, scanned pages) and where
each line of it is. It stores:

- `ocr(content_id, width, height, text)`: all the text, one line per line, in reading order. An
  image with no text gets a row with `text = ''`, so it isn't mistaken for one not done yet.
- `ocr_lines(content_id, line, text, score, x, y, w, h, quad)`: each line with its position, in
  pixels of the upright image (EXIF orientation applied, so the same as a viewer shows it).
  `x, y, w, h` is the bounding box. `quad` is the exact box as JSON, `[[x,y], [x,y], [x,y],
  [x,y]]`, which is rotated for slanted text. It starts at the text's own top-left corner and goes
  clockwise, so upside-down or sideways text gives the right corner first.

It reads JPEG, PNG, GIF, WebP, BMP, TIFF, HEIC/HEIF and AVIF. It's tuned for English. Common
accented letters (é, ü, ñ) are covered, but other scripts aren't.

To find images by their text and see where it is:

```sql
SELECT files.path, l.text, l.x, l.y, l.w, l.h
FROM ocr_lines AS l JOIN files USING (content_id)
WHERE l.text LIKE '%invoice%';
```

## How it works

It uses [PaddleOCR](https://github.com/PaddlePaddle/PaddleOCR)'s models, converted to ONNX and run
with ONNX Runtime. There are three steps:

1. **Detect.** A segmentation model marks the pixels that are text, and each blob becomes a box
   around one line. Boxes can be rotated.
2. **Orient.** Each line is cut out and straightened. Tall, narrow boxes are taken to be vertical
   text and turned on their side. A classifier then turns any line that's upside down the right way
   up.
3. **Read.** A recognition model reads each line. Lines with a mean confidence below 0.5 are
   dropped. These are mostly textures such as brick or foliage that the detector mistook for text.

Lines are put in reading order along the direction the text runs. A slanted sign or an upside-down
scan is read in its own order, not the image's. Two columns side by side are interleaved row by
row, because there's no layout analysis.

## Limits and cost

| What | Value |
|---|---|
| Detection resolution | Scaled to about 3 megapixels. A 4K screenshot's 12 px text still reads. |
| Tall images (scrolling captures) | Kept at full width and run in overlapping bands, up to 16 of them (about 1080 × 35000). |
| Huge JPEGs | Over 25 megapixels, decoded at half size. Coordinates are still given at full size. |
| Largest image | 50 megapixels after that halving. Larger images are refused. |
| Time | About 0.5 to 3 s an image on one core, and 13 s for a 1080 × 35000 capture. |
| Memory | Peaks at 150 to 600 MB a run, and 900 MB at worst (the longest captures). |

Four runs at once at the worst case come to about 3.6 GB, within the service's `MemoryMax=4G`.

## Models

They're pinned by SHA-256, from
[monkt/paddleocr-onnx](https://huggingface.co/monkt/paddleocr-onnx) (Apache 2.0). That repo is a
third-party ONNX conversion of PaddleOCR's own release. The pinned hashes mean a changed file is
refused rather than run. The models are about 17 MB in all:

| Step | Model | Why this one |
|---|---|---|
| Detect | PP-OCRv3 mobile | It matched the v4 mobile detector in testing, at half the size and a bit faster, and it kept small text that v4 lost at 2 MP. The v5 server detector used 3.4 GB and 8× the time, for no gain. |
| Orient | PP-LCNet x1.0 text-line orientation | |
| Read | PP-OCRv5 mobile, English | It scored better than the Latin-script model on English screenshots. |

## Deploying

This works the same way as the [keywords driver](../keywords/README.md). The host needs only uv,
either on `PATH` or in `~/.local/bin`. `describe` is answered by the shell. `init` installs the
environment and downloads the models into `~/.cache/indexer-ocr/<key>/`, or under
`$OCR_MODEL_DIR`. To do that ahead of time:

```sh
/usr/local/libexec/indexer/drivers/ocr setup
```

To try it on an image without a database:

```sh
/usr/local/libexec/indexer/drivers/ocr read photo.jpg
```

This prints one line per text line: the confidence, then `x y w h`, then the text.

## Changing it

- **Dependencies:** edit the `# /// script` block, then run `uv lock --script ocr.py` and rebuild.
- **Another language:** the same repo has PP-OCRv5 recognition models for other scripts, such as
  `languages/latin` (with ő, ł, ß and more), `chinese`, `korean` and `eslav`. Change `REC_ONNX`,
  `REC_DICT` and their hashes. Images already done keep their old text, because raising the driver
  version doesn't reprocess content.
