#!/bin/sh
# /// script
# # The cap keeps a fresh host off a Python that onnxruntime has no wheels for yet.
# requires-python = ">=3.12,<3.15"
# dependencies = [
#     "certifi",
#     "numpy",
#     "onnxruntime",
#     "opencv-python-headless",
#     "pillow",
#     "pillow-heif",
# ]
#
# [tool.uv]
# # uv's own Pythons bundle a recent SQLite (STRICT tables need 3.37+); a distro Python may not.
# python-preference = "only-managed"
# ///
''':'
# This file is a shell script that hands itself to uv, and Python reads this part as a string.
# `describe` is answered here, without uv: the first `uv run` downloads Python and every
# dependency before any of the script runs, which takes far longer than describe is allowed.
# That first install happens in `init` instead, which has a minute.
case "${1:-}" in
describe)
    # The MIME types must match what open_image() can decode.
    cat <<'EOF'
name: ocr
version: 1
mime:
  - image/jpeg
  - image/png
  - image/gif
  - image/webp
  - image/bmp
  - image/x-ms-bmp
  - image/tiff
  - image/heic
  - image/heif
  - image/avif
EOF
    exit 0 ;;
esac
# systemd's PATH leaves out ~/.local/bin, where uv's installer puts it.
PATH="$PATH:${HOME:-/root}/.local/bin:${HOME:-/root}/.cargo/bin"
exec uv run --script --quiet --locked "$0" "$@"
'''
"""OCR driver: the text in an image, and where each line of it is.

PaddleOCR's PP-OCR pipeline, run with ONNX Runtime:

  1. detect   a segmentation model marks text pixels; each blob becomes a (possibly rotated)
              box around one line of text
  2. orient   each line is cut out and straightened, and a classifier turns it the right way up
              if it's upside down
  3. read     a CTC recognition model reads the line

Results go in tables this driver owns:

    ocr(content_id, width, height, text)               -- all the text, one line per line
    ocr_lines(content_id, line, text, score, x, y, w, h, quad)

    ocr describe
    ocr init  <db>
    ocr run   <db> <content_id> <path>
    ocr setup                          # download the models; no database needed
    ocr read  <path>                   # print what it finds, without a database

The models are downloaded by `setup` or else by `init`, into $OCR_MODEL_DIR (default
~/.cache/indexer-ocr). `run` and `read` never touch the network.
"""

import hashlib
import json
import math
import os
import sqlite3
import sys
import threading
import urllib.parse
import urllib.request
from pathlib import Path

NAME = "ocr"

SCHEMA = """
CREATE TABLE IF NOT EXISTS ocr (
    content_id  INTEGER PRIMARY KEY REFERENCES content(content_id) ON DELETE CASCADE,
    width       INTEGER NOT NULL,  -- of the image upright (EXIF orientation applied), in pixels;
    height      INTEGER NOT NULL,  -- every coordinate in ocr_lines is in this space
    text        TEXT    NOT NULL   -- the lines in reading order, joined by \\n; '' if none
) STRICT;
CREATE TABLE IF NOT EXISTS ocr_lines (
    content_id  INTEGER NOT NULL REFERENCES content(content_id) ON DELETE CASCADE,
    line        INTEGER NOT NULL,  -- 1-based, in reading order
    text        TEXT    NOT NULL,
    score       REAL    NOT NULL,  -- mean per-character confidence, 0 to 1
    x           INTEGER NOT NULL,  -- axis-aligned bounding box: left,
    y           INTEGER NOT NULL,  -- top,
    w           INTEGER NOT NULL,  -- width
    h           INTEGER NOT NULL,  -- and height
    quad        TEXT    NOT NULL,  -- JSON [[x,y] x4]: the exact box, which is rotated for slanted
                                   -- text, starting at the text's own top-left and going clockwise
    PRIMARY KEY (content_id, line)
) STRICT;
"""

# PP-OCR models converted to ONNX, pinned and checked by hash. Detection is the v3 mobile model:
# on test images it matched the v4 mobile one, at half the size and a bit faster, and still found
# small text where v4 lost it; the v5 server model took ~3.4 GB and 8x the time for no gain.
# Recognition is v5 mobile English, which also covers the common accented Latin letters.
MODEL_REPO = "monkt/paddleocr-onnx"
MODEL_REVISION = "7b02d0a30a07ba2b92ad1ff5a8941ae2c633de65"
DET_ONNX = "detection/v3/det.onnx"
CLS_ONNX = "preprocessing/textline-orientation/PP-LCNet_x1_0_textline_ori.onnx"
REC_ONNX = "languages/english/rec.onnx"
REC_DICT = "languages/english/dict.txt"
MODEL_FILES = {
    DET_ONNX: "ee40e80071ba3a320d4efda75f3e22047a7d049e9bf7bcaaf9daea23fc21b935",
    CLS_ONNX: "34ec07c0bcd591da2ae6651924a1d8fb85f7ca60ac9a58ac417ecf12a5fc1e1a",
    REC_ONNX: "4e16deb22c4da6468bdca539b2cd3c8687825538b67109177c47d359ab994cd7",
    REC_DICT: "e025a66d31f327ba0c232e03f407ae8d105e1e709e7ccb3f408aa778c24e70d6",
}

# Detection. The image is scaled to about DET_PIXELS for the detector, which is what sets memory:
# ~600 MB peak per run at 3 MP, against ~440 at 2 and ~720 at 4. But a tall image's width is never
# shrunk below DET_MIN_SHORT, so a long scrolling screenshot isn't squashed until its text is
# unreadable; it's run in overlapping bands down its length instead.
DET_PIXELS = 3_000_000
DET_MIN_SHORT = 1080
DET_OVERLAP = 256  # detector pixels; a line taller than half this, on a tiled image, may be lost
MAX_TILES = 16  # a 1080 x 35000 capture; past this, the whole image is scaled down instead
DET_THRESH = 0.3  # pixel probability that counts as text
BOX_THRESH = 0.6  # mean probability inside a box to keep it
UNCLIP = 1.5  # the detector marks the core of each line; boxes are grown by this to cover it all
MAX_BOXES = 1000
MEAN = (0.485, 0.456, 0.406)
STD = (0.229, 0.224, 0.225)

# Recognition. Lines read with less mean confidence than MIN_SCORE are dropped: below it they're
# mostly texture (brick, foliage, fabric) that the detector took for text.
REC_HEIGHT = 48
REC_MAX_WIDTH = 3200  # a longer line is squeezed to fit
REC_BATCH = 8
MIN_SCORE = 0.5
CLS_FLIP = 0.9  # orientation classifier's confidence needed to turn a line upside down

MAX_PIXELS = 50_000_000  # after a large JPEG's reduced decode; ~150 MB as RGB
JPEG_HALVE_ABOVE = 25_000_000  # a 50 MP phone photo is read at half size; its text survives that
TIMEOUT_SECONDS = 300  # our own limit, well inside the scheduler's 10 minutes
BUSY_TIMEOUT_SECONDS = 30


class UsageError(Exception):
    pass


class DriverError(Exception):
    pass


# --- Models --------------------------------------------------------------------------------------


def model_dir() -> Path:
    # Named for exactly what's in it, so changing the models never reuses a stale directory.
    key = hashlib.sha256(repr((MODEL_REPO, MODEL_REVISION, sorted(MODEL_FILES.items()))).encode())
    base = os.environ.get("OCR_MODEL_DIR")
    if not base:
        cache = os.environ.get("XDG_CACHE_HOME") or Path.home() / ".cache"
        base = Path(cache) / "indexer-ocr"
    return Path(base) / key.hexdigest()[:16]


def model_present() -> bool:
    return all((model_dir() / f).is_file() for f in MODEL_FILES)


def download_model() -> None:
    """Fetches the pinned files into a temporary directory, checks them, then renames it into
    place, so a download that's interrupted leaves nothing that looks complete."""
    import shutil
    import ssl

    import certifi

    final = model_dir()
    if model_present():
        return
    final.parent.mkdir(parents=True, exist_ok=True)
    tmp = final.with_name(f".{final.name}.{os.getpid()}")
    ctx = ssl.create_default_context(cafile=certifi.where())
    try:
        for name, sha256 in MODEL_FILES.items():
            url = f"https://huggingface.co/{MODEL_REPO}/resolve/{MODEL_REVISION}/{name}"
            dest = tmp / name
            dest.parent.mkdir(parents=True, exist_ok=True)
            digest = hashlib.sha256()
            with urllib.request.urlopen(url, context=ctx, timeout=30) as r, open(dest, "wb") as f:
                while block := r.read(1 << 20):
                    digest.update(block)
                    f.write(block)
            if digest.hexdigest() != sha256:
                raise DriverError(f"{name}: sha256 {digest.hexdigest()}, expected {sha256}")
        try:
            tmp.rename(final)
        except OSError:
            if not model_present():  # else another process got there first, which is fine
                raise
    finally:
        shutil.rmtree(tmp, ignore_errors=True)
    print(f"models in {final}")


class Models:
    def __init__(self) -> None:
        import onnxruntime

        d = model_dir()
        if not model_present():
            raise DriverError(f"models not found in {d}; run `{NAME} setup`")
        opts = onnxruntime.SessionOptions()
        opts.intra_op_num_threads = 1  # up to four runs share the machine
        opts.inter_op_num_threads = 1
        # No arena: it holds on to the peak allocation, and memory is what limits us.
        opts.enable_cpu_mem_arena = False
        opts.log_severity_level = 3

        def load(name):
            return onnxruntime.InferenceSession(str(d / name), opts,
                                                providers=["CPUExecutionProvider"])

        self.det, self.cls, self.rec = load(DET_ONNX), load(CLS_ONNX), load(REC_ONNX)
        with open(d / REC_DICT, encoding="utf-8") as f:
            # Class 0 is CTC's blank, and the model adds a space after the dictionary.
            self.chars = ["", *(line.rstrip("\r\n") for line in f), " "]


# --- Image ---------------------------------------------------------------------------------------


def open_image(path: str):
    """Decodes the image at `path` upright, as a BGR array (the channel order PaddleOCR's models
    were trained on), and returns it with the factor from its coordinates to the full-size
    image's: 2 when a huge JPEG was decoded at half size, else 1."""
    import cv2
    import numpy as np
    from PIL import Image, ImageFile, ImageOps
    import pillow_heif

    pillow_heif.register_heif_opener()
    # We check the size ourselves below, after JPEG's reduced decode has had its chance.
    Image.MAX_IMAGE_PIXELS = None
    # An image cut short (an interrupted copy, a camera that died mid-write) still shows most of
    # its text, and viewers display it; read it rather than fail it three times.
    ImageFile.LOAD_TRUNCATED_IMAGES = True
    # O_NOFOLLOW: the indexer gave us a regular file; don't follow a symlink swapped in for it.
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_CLOEXEC)
    with os.fdopen(fd, "rb") as f:
        try:
            im = Image.open(f)
            full = im.size
            if full[0] * full[1] > JPEG_HALVE_ABOVE:
                im.draft("RGB", (full[0] // 2, full[1] // 2))  # a no-op for anything but JPEG
            if im.width * im.height > MAX_PIXELS:
                raise DriverError(f"{im.width}x{im.height} is more than {MAX_PIXELS} pixels")
            im.load()
        except DriverError:
            raise
        except (OSError, SyntaxError, ValueError, Image.DecompressionBombError) as e:
            raise DriverError(f"can't decode image: {e}") from e
    factor = full[0] / im.width
    im = ImageOps.exif_transpose(im)
    if im.mode in ("RGBA", "LA", "PA") or (im.mode == "P" and "transparency" in im.info):
        # Transparent areas would otherwise turn black, and black text on them with it.
        bg = Image.new("RGBA", im.size, "white")
        im = Image.alpha_composite(bg, im.convert("RGBA"))
    im = im.convert("RGB")
    # One copy out of Pillow, then swapped to BGR in place, so a big image is held at most twice.
    arr = np.array(im)
    del im
    cv2.cvtColor(arr, cv2.COLOR_RGB2BGR, dst=arr)
    return arr, factor


# --- Detection -----------------------------------------------------------------------------------


def det_scale(h: int, w: int) -> float:
    """The scale to run the detector at: DET_PIXELS in all, but for a tall image, with the width
    kept at DET_MIN_SHORT or more, unless that would take more than MAX_TILES tiles. Only tall
    images are tiled, into horizontal bands: a band boundary never cuts across a line of
    (horizontal) text, as a vertical one would."""
    s = math.sqrt(DET_PIXELS / (h * w))
    if h > w:
        s = max(s, min(DET_MIN_SHORT / w, math.sqrt(DET_PIXELS * MAX_TILES * 0.8 / (h * w))))
    return min(s, 1.0)


def detect(models: Models, img):
    """The text lines in `img`, each as a 4-point box (float32, image coordinates, clockwise from
    top-left) and its score, in no particular order."""
    import cv2
    import numpy as np

    h, w = img.shape[:2]
    s = det_scale(h, w)
    # Sizes must be multiples of 32 for the detector.
    rh, rw = (max(32, round(n * s / 32) * 32) for n in (h, w))
    small = cv2.resize(img, (rw, rh), interpolation=cv2.INTER_AREA if s < 1 else cv2.INTER_LINEAR)

    # Horizontal bands, each within DET_PIXELS (give or take the rounding to 32), overlapping by
    # at least DET_OVERLAP (the last band is moved up to end at the bottom, so it may overlap
    # more). A box belongs to the band on its centre's side of the middle of an overlap.
    span = rh
    if rh * rw > DET_PIXELS * 1.1:
        span = max(DET_OVERLAP * 2, DET_PIXELS // rw // 32 * 32)
    starts = [0]
    while starts[-1] + span < rh:
        starts.append(min(starts[-1] + span - DET_OVERLAP, rh - span))
    cuts = [0, *((a + span + b) / 2 for a, b in zip(starts, starts[1:])), rh]

    mean = np.array(MEAN, np.float32) * 255
    inv_std = 1 / (np.array(STD, np.float32) * 255)
    boxes = []
    for i, top in enumerate(starts):
        x = ((small[top:top + span].astype(np.float32) - mean) * inv_std).transpose(2, 0, 1)[None]
        prob = models.det.run(None, {"x": x})[0][0, 0]
        del x
        lo, hi = cuts[i], cuts[i + 1]
        for pts, score in boxes_from_map(prob):
            pts[:, 1] += top
            if lo <= pts[:, 1].mean() < hi:
                boxes.append((pts, score))
        if len(boxes) >= MAX_BOXES:
            break

    out = []
    for pts, score in boxes[:MAX_BOXES]:
        pts[:, 0] = np.clip(pts[:, 0] * w / rw, 0, w)
        pts[:, 1] = np.clip(pts[:, 1] * h / rh, 0, h)
        out.append((corners(pts), score))
    return out


def boxes_from_map(prob):
    """DB post-processing: each blob of likely-text pixels becomes its minimum-area rectangle,
    kept if the pixels under it are confident enough, then grown by UNCLIP to cover the whole
    line (the detector is trained to mark a shrunken core of each one)."""
    import cv2
    import numpy as np

    mh, mw = prob.shape
    contours, _ = cv2.findContours((prob > DET_THRESH).astype(np.uint8), cv2.RETR_LIST,
                                   cv2.CHAIN_APPROX_SIMPLE)
    for c in contours[:MAX_BOXES]:
        (cx, cy), (bw, bh), angle = cv2.minAreaRect(c)
        if min(bw, bh) < 3:
            continue
        pts = cv2.boxPoints(((cx, cy), (bw, bh), angle))
        x0, y0 = np.clip(np.floor(pts.min(0)).astype(int), 0, [mw - 1, mh - 1])
        x1, y1 = np.clip(np.ceil(pts.max(0)).astype(int), 0, [mw - 1, mh - 1])
        mask = np.zeros((y1 - y0 + 1, x1 - x0 + 1), np.uint8)
        cv2.fillPoly(mask, [(pts - [x0, y0]).round().astype(np.int32)], 1)
        score = cv2.mean(prob[y0:y1 + 1, x0:x1 + 1], mask)[0]
        if score < BOX_THRESH:
            continue
        # Offsetting a rectangle outwards by d, as PaddleOCR does with a polygon clipper, gives a
        # rounded rectangle whose minimum-area rectangle is simply d bigger on every side.
        d = bw * bh * UNCLIP / (2 * (bw + bh))
        bw, bh = bw + 2 * d, bh + 2 * d
        if min(bw, bh) < 5:
            continue
        yield cv2.boxPoints(((cx, cy), (bw, bh), angle)), score


def corners(pts):
    """The 4 points ordered top-left, top-right, bottom-right, bottom-left."""
    import numpy as np

    by_x = pts[np.argsort(pts[:, 0], kind="stable")]
    left = by_x[:2][np.argsort(by_x[:2, 1], kind="stable")]
    right = by_x[2:][np.argsort(by_x[2:, 1], kind="stable")]
    return np.array([left[0], right[0], right[1], left[1]], np.float32)


def reading_order(lines):
    """Sorts lines (text, score, quad, with quad[0] the text's own top-left) into rows, and each
    row from start to end, as the text itself runs: the direction it's read in is the average
    over all lines, so a slanted, sideways or upside-down image is read in its own order, not in
    the image's. Two lines are in one row if their centres are within half a line height of each
    other, measured across the text."""
    import numpy as np

    if not lines:
        return lines
    runs = np.array([q[1] - q[0] for _, _, q in lines], np.float64)
    u = (runs / np.maximum(np.linalg.norm(runs, axis=1, keepdims=True), 1e-9)).sum(0)
    # Directions that mostly cancel out (as many lines one way as the other) mean no clear
    # orientation; fall back to the image's.
    u = u / np.linalg.norm(u) if np.linalg.norm(u) > len(lines) / 4 else np.array([1.0, 0.0])
    v = np.array([-u[1], u[0]])  # across the text, pointing down the page

    keyed = []
    for line in lines:
        q = line[2]
        c = q.mean(0)
        keyed.append((float(c @ v), float(c @ u), float(np.linalg.norm(q[3] - q[0])), line))
    keyed.sort(key=lambda k: k[0])
    rows: list[list] = []
    for k in keyed:
        if rows:
            row = rows[-1]
            across = sum(r[0] for r in row) / len(row)
            height = max(k[2], max(r[2] for r in row))
            if abs(k[0] - across) < height / 2:
                row.append(k)
                continue
        rows.append([k])
    return [k[3] for row in rows for k in sorted(row, key=lambda k: k[1])]


# --- Recognition ---------------------------------------------------------------------------------


def cut_out(img, quad):
    """The line inside `quad`, straightened to a horizontal strip. A box much taller than it's
    wide is taken to be vertical text and turned a quarter left; if that leaves it upside down,
    the orientation classifier turns it the rest of the way. Returns the strip and how many
    corners `quad` was rotated by to match it, so quad[k:] + quad[:k] starts at the text's own
    top-left."""
    import cv2
    import numpy as np

    w = max(1, round(max(np.linalg.norm(quad[0] - quad[1]), np.linalg.norm(quad[2] - quad[3]))))
    h = max(1, round(max(np.linalg.norm(quad[0] - quad[3]), np.linalg.norm(quad[1] - quad[2]))))
    m = cv2.getPerspectiveTransform(quad, np.float32([[0, 0], [w, 0], [w, h], [0, h]]))
    strip = cv2.warpPerspective(img, m, (w, h), flags=cv2.INTER_CUBIC,
                                borderMode=cv2.BORDER_REPLICATE)
    if h >= 1.5 * w:
        # Turned a quarter left, the strip's top-left is what was its top-right.
        return np.ascontiguousarray(np.rot90(strip)), 1
    return strip, 0


def upside_down(models: Models, strips) -> list[bool]:
    import cv2
    import numpy as np

    mean = np.array(MEAN, np.float32) * 255
    inv_std = 1 / (np.array(STD, np.float32) * 255)
    out = []
    for i in range(0, len(strips), 32):
        x = np.stack([((cv2.resize(s, (160, 80)).astype(np.float32) - mean) * inv_std)
                      .transpose(2, 0, 1) for s in strips[i:i + 32]])
        p = models.cls.run(None, {"x": x})[0]
        out.extend(bool(q[1] > CLS_FLIP) for q in p)
    return out


def recognize(models: Models, strips) -> list[tuple[str, float]]:
    """Reads each strip, in batches of similar width so little of each batch is padding."""
    import cv2
    import numpy as np

    out: list[tuple[str, float]] = [("", 0.0)] * len(strips)
    ratio = [s.shape[1] / s.shape[0] for s in strips]
    order = sorted(range(len(strips)), key=ratio.__getitem__)
    for i in range(0, len(order), REC_BATCH):
        ids = order[i:i + REC_BATCH]
        width = min(REC_MAX_WIDTH, max(320, math.ceil(REC_HEIGHT * ratio[ids[-1]])))
        x = np.zeros((len(ids), 3, REC_HEIGHT, width), np.float32)
        for k, j in enumerate(ids):
            sw = min(width, math.ceil(REC_HEIGHT * ratio[j]))
            r = cv2.resize(strips[j], (sw, REC_HEIGHT), interpolation=cv2.INTER_LINEAR)
            x[k, :, :, :sw] = (r.astype(np.float32) / 127.5 - 1).transpose(2, 0, 1)
        probs = models.rec.run(None, {"x": x})[0]
        # Greedy CTC: the best class at each step, repeats merged, blanks dropped.
        best, conf = probs.argmax(2), probs.max(2)
        for k, j in enumerate(ids):
            seq = best[k]
            keep = (seq != 0) & np.concatenate([[True], seq[1:] != seq[:-1]])
            text = "".join(models.chars[c] for c in seq[keep]).strip()
            out[j] = (text, float(conf[k][keep].mean()) if keep.any() else 0.0)
    return out


def ocr(models: Models, path: str):
    """Returns (width, height, lines), where each line is (text, score, quad) with the quad in
    full-size image coordinates, in reading order."""
    import numpy as np

    img, factor = open_image(path)
    h, w = img.shape[:2]
    boxes = detect(models, img)
    lines = []
    if boxes:
        cuts = [cut_out(img, q) for q, _ in boxes]
        strips = [s for s, _ in cuts]
        turns = [k for _, k in cuts]
        for i, flip in enumerate(upside_down(models, strips)):
            if flip:
                strips[i] = np.ascontiguousarray(strips[i][::-1, ::-1])
                turns[i] += 2
        for (quad, _), k, (text, score) in zip(boxes, turns, recognize(models, strips)):
            if text and score >= MIN_SCORE:
                k %= 4
                quad = np.concatenate([quad[k:], quad[:k]]) * factor
                lines.append((text, score, quad))
    return round(w * factor), round(h * factor), reading_order(lines)


def bounds(quad, width: int, height: int) -> tuple[int, int, int, int]:
    x0, y0 = (max(0, math.floor(v)) for v in quad.min(0))
    x1, y1 = min(width, math.ceil(quad[:, 0].max())), min(height, math.ceil(quad[:, 1].max()))
    return x0, y0, max(0, x1 - x0), max(0, y1 - y0)


# --- Driver --------------------------------------------------------------------------------------


def open_db(path: str) -> sqlite3.Connection:
    # mode=rw: a wrong path is an error, not a new empty database. isolation_level=None leaves
    # transactions to us.
    uri = "file:" + urllib.parse.quote(path) + "?mode=rw"
    db = sqlite3.connect(uri, uri=True, timeout=BUSY_TIMEOUT_SECONDS, isolation_level=None)
    db.execute("PRAGMA foreign_keys = ON")
    return db


def init(db_path: str) -> None:
    db = open_db(db_path)
    try:
        db.executescript(SCHEMA)
    finally:
        db.close()
    # On a fresh install, uv has just spent part of init's 60 seconds installing the environment;
    # this is about 17 MB more. If time runs out, the next start carries on from what's cached.
    download_model()


def run(db_path: str, content_id: int, path: str) -> None:
    # Check the content still exists, then close: the slow part below holds no connection.
    db = open_db(db_path)
    try:
        row = db.execute("SELECT 1 FROM content WHERE content_id = ?", (content_id,)).fetchone()
    finally:
        db.close()
    if row is None:
        raise DriverError(f"content {content_id} no longer exists")

    try:
        width, height, lines = ocr(Models(), path)
    except FileNotFoundError as e:
        raise DriverError(f"{path}: {e.strerror}") from e

    rows = []
    for n, (text, score, quad) in enumerate(lines, 1):
        x, y, w, h = bounds(quad, width, height)
        rows.append((content_id, n, text, score, x, y, w, h,
                     json.dumps([[round(float(a)), round(float(b))] for a, b in quad])))
    db = open_db(db_path)
    try:
        db.execute("BEGIN IMMEDIATE")
        db.execute(
            """INSERT INTO ocr (content_id, width, height, text) VALUES (?, ?, ?, ?)
               ON CONFLICT (content_id) DO UPDATE SET
                   width = excluded.width, height = excluded.height, text = excluded.text""",
            (content_id, width, height, "\n".join(t for t, _, _ in lines)),
        )
        db.execute("DELETE FROM ocr_lines WHERE content_id = ?", (content_id,))
        db.executemany("INSERT INTO ocr_lines VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)", rows)
        db.execute("COMMIT")
    except sqlite3.IntegrityError as e:
        if "FOREIGN KEY" in str(e):
            raise DriverError(f"content {content_id} was removed while running") from e
        raise
    finally:
        db.close()  # rolls back anything uncommitted
    print(f"{len(lines)} lines, {sum(len(t) for t, _, _ in lines)} characters")


def read(path: str) -> None:
    width, height, lines = ocr(Models(), path)
    print(f"{width}x{height}, {len(lines)} lines")
    for text, score, quad in lines:
        x, y, w, h = bounds(quad, width, height)
        print(f"{score:.2f}  {x:5} {y:5} {w:5} {h:4}  {text}")


def on_timeout() -> None:
    # From a thread, so it fires even while the main thread is inside native code.
    sys.stdout.flush()
    os.write(2, f"{NAME}: timed out after {TIMEOUT_SECONDS}s\n".encode())
    os._exit(1)


def parse_id(s: str) -> int:
    if not s.isascii() or not s.isdigit() or int(s) <= 0:
        raise UsageError
    return int(s)


def main(argv: list[str]) -> int:
    args = argv[1:]
    try:
        if args == ["setup"]:
            download_model()
        elif len(args) == 2 and args[0] == "init":
            init(args[1])
        elif len(args) == 4 and args[0] == "run":
            content_id = parse_id(args[2])
            timer = threading.Timer(TIMEOUT_SECONDS, on_timeout)
            timer.daemon = True
            timer.start()
            run(args[1], content_id, args[3])
        elif len(args) == 2 and args[0] == "read":
            read(args[1])
        else:
            raise UsageError
    except UsageError:
        print(f"usage: {NAME} describe | init <db> | run <db> <content_id> <path> | setup"
              " | read <path>", file=sys.stderr)
        return 2
    except Exception as e:  # noqa: BLE001 -- the last line of output is the job's error
        print(f"{NAME}: {type(e).__name__ + ': ' if not isinstance(e, DriverError) else ''}{e}",
              file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
