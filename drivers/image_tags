#!/bin/sh
# /// script
# # The cap keeps a fresh host off a Python that onnxruntime has no wheels for yet.
# requires-python = ">=3.12,<3.15"
# dependencies = [
#     "certifi",
#     "numpy",
#     "onnxruntime",
#     "pillow",
#     "pillow-heif",
#     "tokenizers",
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
name: image_tags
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
"""Image tags driver: a few words for what's in a photo ("concert, stage, crowd").

Zero-shot tagging with SigLIP: the photo and every tag in TAGS are embedded into the same space,
and SigLIP scores each pair on its own, as a yes/no, so a photo can match several tags or none.
Only the vision half of the model runs per photo; the tags are embedded once and cached.

Results go in tables this driver owns:

    image_tags(content_id, rank, tag, score)
    image_tags_embedding(content_id, model, embedding)  -- for text-to-image search later

    image_tags describe
    image_tags init  <db>
    image_tags run   <db> <content_id> <path>
    image_tags setup                          # download the model, embed the tags

The model is downloaded by `setup` or else by `init`, into $IMAGE_TAGS_MODEL_DIR (default
~/.cache/indexer-image-tags). `run` never touches the network.
"""

import fcntl
import hashlib
import os
import sqlite3
import sys
import threading
import urllib.parse
import urllib.request
from pathlib import Path

NAME = "image_tags"

SCHEMA = """
CREATE TABLE IF NOT EXISTS image_tags (
    content_id  INTEGER NOT NULL REFERENCES content(content_id) ON DELETE CASCADE,
    rank        INTEGER NOT NULL,  -- 1 is the best
    tag         TEXT    NOT NULL,
    score       REAL    NOT NULL,  -- SigLIP logit: higher is surer; 0 is a 50% match
    PRIMARY KEY (content_id, rank)
) STRICT;
CREATE INDEX IF NOT EXISTS image_tags_tag ON image_tags(tag);
CREATE TABLE IF NOT EXISTS image_tags_embedding (
    content_id  INTEGER PRIMARY KEY REFERENCES content(content_id) ON DELETE CASCADE,
    model       TEXT    NOT NULL,  -- MODEL_ID; embeddings from different models don't compare
    embedding   BLOB    NOT NULL   -- unit-length float32, little-endian
) STRICT;
"""

# SigLIP base, 224 px, pinned and checked by hash. The 4-bit vision model is what runs per photo:
# it picked the same top tags as the full and 8-bit ones on every test photo, at ~200 MB peak per
# run against ~260 MB for 8-bit. The text model is only used to embed TAGS.
MODEL_ID = "siglip-base-patch16-224"
MODEL_REPO = "Xenova/siglip-base-patch16-224"
MODEL_REVISION = "4649052661e53c7000355844105f8a1792088239"
VISION_ONNX = "onnx/vision_model_q4.onnx"
TEXT_ONNX = "onnx/text_model_quantized.onnx"
MODEL_FILES = {
    VISION_ONNX: "ffb4672d02e3e5995f1cb3bf7308c459017014b11a4b129b2762c6872ffb2524",
    TEXT_ONNX: "ad0329b1f35acc66d8953ff2559ce358da8eb0a7011794cf951523d63a4dbce2",
    "tokenizer.json": "4a17c975210be5ab4c36b47d8dae4eefb866dbfb1e676e394aad85dc30a3ae08",
}
# SigLIP's learned logit = scale * cosine + bias. The ONNX export leaves them out; these are from
# google/siglip-base-patch16-224's weights (exp(logit_scale) and logit_bias).
LOGIT_SCALE = 117.330765
LOGIT_BIAS = -12.932437
IMAGE_SIZE = 224
TEXT_TOKENS = 64  # SigLIP was trained with text padded to exactly this
PAD_ID = 1
TEMPLATE = "a photo of {}"  # ranked better than SigLIP's "This is a photo of {}." in testing

# A tag is kept if it's within WITHIN of the best tag's logit and above MIN_LOGIT. Zero-shot
# logits for correct tags mostly land between -6 and 0; below -8 is noise, and a photo where
# nothing clears that (a black frame, say) gets no tags.
MAX_TAGS = 6
MIN_LOGIT = -8.0
WITHIN = 4.0

MAX_PIXELS = 50_000_000  # after JPEG's reduced decode; ~150 MB as RGB
TIMEOUT_SECONDS = 300  # our own limit, well inside the scheduler's 10 minutes
BUSY_TIMEOUT_SECONDS = 30

# Changing this list changes the cache key, so the tags are re-embedded on the next run. Photos
# already tagged keep their old tags, as raising the driver version doesn't reprocess content.
TAGS = """
person, people, crowd, child, baby, selfie, portrait, group photo, family, couple,
dog, puppy, cat, kitten, bird, horse, cow, sheep, pig, chicken, duck, fish, rabbit, deer, bear,
elephant, giraffe, zebra, lion, tiger, monkey, squirrel, butterfly, insect, snake, lizard, turtle,
whale, dolphin, seal, owl, parrot, pigeon, seagull, goat, camel, fox, frog,
food, breakfast, pizza, burger, sandwich, pasta, sushi, salad, soup, steak, barbecue, dessert,
cake, birthday cake, cookies, ice cream, chocolate, bread, fruit, vegetables, coffee, tea, beer,
wine, cocktail, restaurant, kitchen, cooking,
landscape, mountain, hill, forest, tree, flower, garden, park, field, desert, beach, ocean, lake,
river, waterfall, island, cliff, cave, canyon, volcano, glacier, snow, sky, clouds, sunset,
sunrise, night sky, stars, moon, rainbow, storm, rain, fog, autumn leaves, rocks,
city, street, skyline, skyscraper, building, house, architecture, bridge, road, highway, market,
shop, church, cathedral, temple, mosque, castle, ruins, monument, statue, tower, lighthouse,
harbor, airport, train station, subway, parking lot, construction site, factory, farm, village,
neon lights, graffiti,
living room, bedroom, bathroom, office, classroom, library, museum, gym, hospital, hotel room,
stage, sofa, bed, table, chair, desk, window, stairs, bookshelf,
car, truck, bus, motorcycle, bicycle, train, tram, airplane, helicopter, boat, sailboat, ship,
kayak, tractor,
wedding, birthday party, party, concert, festival, parade, protest, conference, graduation,
christmas, halloween, fireworks, camping, hiking, climbing, skiing, snowboarding, surfing,
swimming, running, cycling, fishing, sports, soccer, american football, basketball, tennis,
baseball, golf, yoga, dancing, musician, picnic, shopping, video game,
laptop, computer, smartphone, keyboard, television, camera, headphones, book, newspaper, toy,
balloons, gift, candles, clock, bag, shoes, dress, suit, hat, glasses, jewelry, umbrella, guitar,
piano, drums, painting, sculpture, flag, sign, poster, map, money, tools, potted plant, furniture,
screenshot, document, receipt, handwriting, whiteboard, chart, diagram, meme, drawing,
illustration, cartoon, logo, qr code, id card, menu, presentation slide,
black and white photo, close-up, aerial view, underwater, panorama, night, indoors, outdoors,
summer, winter, autumn, spring
"""
TAG_LIST = [t.strip() for t in TAGS.replace("\n", " ").split(",") if t.strip()]


class UsageError(Exception):
    pass


class DriverError(Exception):
    pass


# --- Model ---------------------------------------------------------------------------------------


def model_dir() -> Path:
    # Named for exactly what's in it, so changing the model never reuses a stale directory.
    key = hashlib.sha256(repr((MODEL_REPO, MODEL_REVISION, sorted(MODEL_FILES.items()))).encode())
    base = os.environ.get("IMAGE_TAGS_MODEL_DIR")
    if not base:
        cache = os.environ.get("XDG_CACHE_HOME") or Path.home() / ".cache"
        base = Path(cache) / "indexer-image-tags"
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
    print(f"model in {final}")


def session(path: Path, threads: int):
    import onnxruntime

    opts = onnxruntime.SessionOptions()
    opts.intra_op_num_threads = threads
    opts.inter_op_num_threads = 1
    # No arena: it holds on to the peak allocation, and memory is what limits us.
    opts.enable_cpu_mem_arena = False
    opts.log_severity_level = 3
    return onnxruntime.InferenceSession(str(path), opts, providers=["CPUExecutionProvider"])


def unit(v):
    import numpy as np

    return v / np.maximum(np.linalg.norm(v, axis=-1, keepdims=True), 1e-12)


def tag_embeddings():
    """The embeddings of TAG_LIST, built once and cached next to the model. Building takes about
    10 seconds on 12 cores and 30 on one, so it happens in `setup` or the first `run`, not in
    `init`, which has the install and download to fit in already. A lock makes concurrent first
    runs wait for one build rather than each doing it."""
    import numpy as np

    d = model_dir()
    if not model_present():
        raise DriverError(f"model not found in {d}; run `{NAME} setup`")
    key = hashlib.sha256(repr((TEMPLATE, TAG_LIST)).encode()).hexdigest()[:16]
    cache = d / f"tags-{key}.npy"
    if cache.is_file():
        return np.load(cache)
    with open(d / "tags.lock", "w") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        if cache.is_file():  # someone else built it while we waited
            return np.load(cache)
        from tokenizers import Tokenizer

        tok = Tokenizer.from_file(str(d / "tokenizer.json"))
        tok.enable_truncation(TEXT_TOKENS)
        tok.enable_padding(length=TEXT_TOKENS, pad_id=PAD_ID)
        text = session(d / TEXT_ONNX, os.cpu_count() or 1)
        enc = tok.encode_batch([TEMPLATE.format(t) for t in TAG_LIST])
        ids = np.array([e.ids for e in enc], dtype=np.int64)
        pooled = [text.run(["pooler_output"], {"input_ids": ids[i : i + 32]})[0]
                  for i in range(0, len(ids), 32)]
        emb = unit(np.concatenate(pooled)).astype(np.float32)
        tmp = cache.with_name(f".{cache.name}.{os.getpid()}")
        with open(tmp, "wb") as f:
            np.save(f, emb)
        os.replace(tmp, cache)
        return emb


# --- Image ---------------------------------------------------------------------------------------


def open_image(path: str):
    """Decodes the image at `path` to RGB, upright, at no more resolution than it needs."""
    from PIL import Image, ImageFile, ImageOps
    import pillow_heif

    pillow_heif.register_heif_opener()
    # We check the size ourselves below, after JPEG's reduced decode has had its chance.
    Image.MAX_IMAGE_PIXELS = None
    # A photo cut short (an interrupted copy, a camera that died mid-write) still shows most of
    # the scene, and viewers display it; tag it rather than fail it three times.
    ImageFile.LOAD_TRUNCATED_IMAGES = True
    # O_NOFOLLOW: the indexer gave us a regular file; don't follow a symlink swapped in for it.
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_CLOEXEC)
    with os.fdopen(fd, "rb") as f:
        try:
            im = Image.open(f)
            # JPEG can decode at 1/2, 1/4 or 1/8 scale directly, which spares decoding all of a
            # 48-megapixel phone photo to get 224 pixels.
            im.draft("RGB", (IMAGE_SIZE * 2, IMAGE_SIZE * 2))
            if im.width * im.height > MAX_PIXELS:
                raise DriverError(f"{im.width}x{im.height} is more than {MAX_PIXELS} pixels")
            im.load()
        except DriverError:
            raise
        except (OSError, SyntaxError, ValueError, Image.DecompressionBombError) as e:
            raise DriverError(f"can't decode image: {e}") from e
    im = ImageOps.exif_transpose(im)
    if im.mode in ("RGBA", "LA", "PA") or (im.mode == "P" and "transparency" in im.info):
        # Transparent areas would otherwise turn black; white is what a viewer shows.
        bg = Image.new("RGBA", im.size, "white")
        im = Image.alpha_composite(bg, im.convert("RGBA"))
    return im.convert("RGB")


def pixels(im):
    """SigLIP's preprocessing: a straight resize to 224x224 (no crop), scaled to [-1, 1]."""
    import numpy as np
    from PIL import Image

    im = im.resize((IMAGE_SIZE, IMAGE_SIZE), Image.Resampling.BICUBIC)
    x = np.asarray(im, dtype=np.float32) / 127.5 - 1.0
    return x.transpose(2, 0, 1)[None]


def tag(path: str):
    import numpy as np

    x = pixels(open_image(path))
    tags = tag_embeddings()
    vision = session(model_dir() / VISION_ONNX, 1)  # up to four runs share the machine
    emb = unit(vision.run(["pooler_output"], {"pixel_values": x})[0][0]).astype(np.float32)
    logits = LOGIT_SCALE * (tags @ emb) + LOGIT_BIAS
    best = float(logits.max())
    floor = max(MIN_LOGIT, best - WITHIN)
    order = np.argsort(-logits)[:MAX_TAGS]
    picked = [(TAG_LIST[i], float(logits[i])) for i in order if logits[i] >= floor]
    return picked, emb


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
    # this is about 200 MB more. If time runs out, the next start carries on from what's cached.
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
        picked, emb = tag(path)
    except FileNotFoundError as e:
        raise DriverError(f"{path}: {e.strerror}") from e

    db = open_db(db_path)
    try:
        db.execute("BEGIN IMMEDIATE")
        db.execute("DELETE FROM image_tags WHERE content_id = ?", (content_id,))
        db.executemany(
            "INSERT INTO image_tags (content_id, rank, tag, score) VALUES (?, ?, ?, ?)",
            [(content_id, rank, t, score) for rank, (t, score) in enumerate(picked, 1)],
        )
        db.execute(
            """INSERT INTO image_tags_embedding (content_id, model, embedding) VALUES (?, ?, ?)
               ON CONFLICT (content_id) DO UPDATE SET
                   model = excluded.model, embedding = excluded.embedding""",
            (content_id, MODEL_ID, emb.astype("<f4").tobytes()),
        )
        db.execute("COMMIT")
    except sqlite3.IntegrityError as e:
        if "FOREIGN KEY" in str(e):
            raise DriverError(f"content {content_id} was removed while running") from e
        raise
    finally:
        db.close()  # rolls back anything uncommitted
    print(", ".join(f"{t} {s:+.1f}" for t, s in picked) if picked else "no tags above threshold")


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
            tag_embeddings()
        elif len(args) == 2 and args[0] == "init":
            init(args[1])
        elif len(args) == 4 and args[0] == "run":
            content_id = parse_id(args[2])
            timer = threading.Timer(TIMEOUT_SECONDS, on_timeout)
            timer.daemon = True
            timer.start()
            run(args[1], content_id, args[3])
        else:
            raise UsageError
    except UsageError:
        print(f"usage: {NAME} describe | init <db> | run <db> <content_id> <path> | setup",
              file=sys.stderr)
        return 2
    except Exception as e:  # noqa: BLE001 -- the last line of output is the job's error
        print(f"{NAME}: {type(e).__name__ + ': ' if not isinstance(e, DriverError) else ''}{e}",
              file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
