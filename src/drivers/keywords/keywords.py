#!/bin/sh
# /// script
# # The cap keeps a fresh host off a Python that onnxruntime has no wheels for yet.
# requires-python = ">=3.12,<3.15"
# dependencies = [
#     "certifi",
#     "numpy",
#     "onnxruntime",
#     "pypdf",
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
    # The MIME types must match EXTRACTORS below.
    cat <<'EOF'
name: keywords
version: 1
mime:
  - text/plain
  - text/markdown
  - text/html
  - application/pdf
  - application/vnd.openxmlformats-officedocument.wordprocessingml.document
  - application/vnd.openxmlformats-officedocument.presentationml.presentation
  - application/vnd.oasis.opendocument.text
  - application/vnd.oasis.opendocument.presentation
  - application/epub+zip
EOF
    exit 0 ;;
esac
# systemd's PATH leaves out ~/.local/bin, where uv's installer puts it.
PATH="$PATH:${HOME:-/root}/.local/bin:${HOME:-/root}/.cargo/bin"
exec uv run --script --quiet --locked "$0" "$@"
'''
"""Keywords driver: the phrases that best capture what a document is about.

This is KeyBERT's method, done with ONNX Runtime instead of torch so four of these fit in the
indexer's memory budget at once: embed the document and every candidate 1-3 word phrase in it
with a sentence-embedding model, then pick the phrases closest to the document, with maximal
marginal relevance (MMR) so they aren't ten rewordings of the same thing.

Results go in a table this driver owns:

    keywords(content_id, rank, keyword, score)

    keywords describe
    keywords init  <db>
    keywords run   <db> <content_id> <path>
    keywords setup                          # download the model; no database needed

The model is downloaded once, by `setup` or else by `init`, into $KEYWORDS_MODEL_DIR (default
~/.cache/indexer-keywords). `run` never touches the network.
"""

import collections
import hashlib
import html.parser
import itertools
import os
import re
import sqlite3
import sys
import threading
import urllib.parse
import urllib.request
import xml.parsers.expat
import zipfile
from pathlib import Path

NAME = "keywords"

SCHEMA = """
CREATE TABLE IF NOT EXISTS keywords (
    content_id  INTEGER NOT NULL REFERENCES content(content_id) ON DELETE CASCADE,
    rank        INTEGER NOT NULL,  -- 1 is the best
    keyword     TEXT    NOT NULL,  -- lower case
    score       REAL    NOT NULL,  -- cosine similarity to the document, -1 to 1
    PRIMARY KEY (content_id, rank)
) STRICT;
CREATE INDEX IF NOT EXISTS keywords_keyword ON keywords(keyword);
"""

# The model, pinned to a revision and checked by hash. English only. The 8-bit quantized export
# picks much the same keywords as the full one at about half the memory (~170 MB peak per run,
# against ~235 MB), which matters with four runs inside the service's 1 GB.
MODEL_REPO = "sentence-transformers/all-MiniLM-L6-v2"
MODEL_REVISION = "1110a243fdf4706b3f48f1d95db1a4f5529b4d41"
MODEL_ONNX = "onnx/model_quint8_avx2.onnx"
MODEL_FILES = {
    MODEL_ONNX: "b941bf19f1f1283680f449fa6a7336bb5600bdcd5f84d10ddc5cd72218a0fd21",
    "tokenizer.json": "be50c3628f2bf5bb5e3a7f17b1f74611b2561a3a27eeab05e5aa30f411572037",
}
MAX_TOKENS = 256  # what the model was trained on

TOP_N = 10
DIVERSITY = 0.5  # MMR: 0 ranks purely by relevance, 1 purely by novelty
MAX_NGRAM = 3
# In a document this long, a multi-word phrase must appear twice to count. One-off phrases are
# mostly accidents of wording ("cellular respiration include"); real terms recur.
REPEAT_ABOVE_WORDS = 1000
MAX_CANDIDATES = 2000  # the most frequent; embedding every phrase in a book is too slow
CHUNK_WORDS = 150  # fits in MAX_TOKENS with room for subword splits
CHUNK_BATCH = 4  # attention memory grows with batch x length^2; 64 full chunks took ~1 GB
MAX_CHUNKS = 64  # spread evenly over the document
MAX_FILE_BYTES = 64 << 20
MAX_TEXT_CHARS = 2_000_000
MAX_PDF_PAGES = 500
# Zip formats (Office, OpenDocument, EPUB): what we'll decompress in all, whatever the headers
# claim, so a zip bomb runs out of budget instead of memory.
MAX_UNZIP_BYTES = 128 << 20
MAX_ZIP_MEMBERS = 5000
TIMEOUT_SECONDS = 300  # our own limit, well inside the scheduler's 10 minutes
BUSY_TIMEOUT_SECONDS = 30

# fmt: off
STOPWORDS = frozenset("""
a about above across after afterwards again against all almost alone along already also although
always am among amongst an and another any anyhow anyone anything anyway anywhere are around as at
back be became because become becomes becoming been before beforehand behind being below beside
besides between beyond both but by can cannot could did do does doing done down due during each eg
either else elsewhere enough etc even ever every everyone everything everywhere except few first
for former formerly from further get gets getting give given go goes going got had has have having
he hence her here hereafter hereby herein hereupon hers herself him himself his how however i ie if
in indeed into is it its itself just keep last latter latterly least less let like likely made make
makes many may me meanwhile might mine more moreover most mostly much must my myself namely neither
never nevertheless next no nobody none noone nor not nothing now nowhere of off often on once one
only onto or other others otherwise our ours ourselves out over own per perhaps please put rather
re really said same say says see seem seemed seeming seems several she should since so some somehow
someone something sometime sometimes somewhere still such than that the their theirs them
themselves then thence there thereafter thereby therefore therein thereupon these they this those
though through throughout thru thus to together too toward towards under until up upon us use used
uses using very via was we well were what whatever when whence whenever where whereafter whereas
whereby wherein whereupon wherever whether which while whither who whoever whole whom whose why
will with within without would yet you your yours yourself yourselves
http https www com org net html
""".split())
# fmt: on

URL_RE = re.compile(r"\b(?:https?://|www\.)\S+", re.IGNORECASE)
# Phrases don't run across punctuation or blank lines.
BREAK_RE = re.compile(r"[^\w\s'’-]+|\n\s*\n")
# A word starts with a letter; digits, apostrophes and hyphens may follow.
WORD_RE = re.compile(r"[^\W\d_](?:[\w'’-]*\w)?")


class UsageError(Exception):
    pass


class DriverError(Exception):
    pass


# --- Model ---------------------------------------------------------------------------------------


def model_dir() -> Path:
    # Named for exactly what's in it, so changing the model never reuses a stale directory.
    key = hashlib.sha256(repr((MODEL_REPO, MODEL_REVISION, sorted(MODEL_FILES.items()))).encode())
    base = os.environ.get("KEYWORDS_MODEL_DIR")
    if not base:
        cache = os.environ.get("XDG_CACHE_HOME") or Path.home() / ".cache"
        base = Path(cache) / "indexer-keywords"
    return Path(base) / key.hexdigest()[:16]


def model_present() -> bool:
    return all((model_dir() / f).is_file() for f in MODEL_FILES)


def download_model() -> None:
    """Fetches the pinned files into a temporary directory, checks them, then renames it into
    place, so a download that's interrupted leaves nothing that looks complete."""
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
        if tmp.exists():
            import shutil

            shutil.rmtree(tmp, ignore_errors=True)
    print(f"model in {final}")


class Embedder:
    def __init__(self) -> None:
        import onnxruntime
        from tokenizers import Tokenizer

        d = model_dir()
        if not model_present():
            raise DriverError(f"model not found in {d}; run `{NAME} setup`")
        self.tokenizer = Tokenizer.from_file(str(d / "tokenizer.json"))
        self.tokenizer.enable_truncation(MAX_TOKENS)
        self.tokenizer.enable_padding()
        opts = onnxruntime.SessionOptions()
        # Up to four runs share the machine, so one thread each. No arena: it holds on to the
        # peak allocation, and memory is what limits us.
        opts.intra_op_num_threads = 1
        opts.inter_op_num_threads = 1
        opts.enable_cpu_mem_arena = False
        opts.log_severity_level = 3
        self.session = onnxruntime.InferenceSession(
            str(d / MODEL_ONNX), opts, providers=["CPUExecutionProvider"]
        )
        self.inputs = {i.name for i in self.session.get_inputs()}

    def embed(self, texts: list[str], batch: int = 64):
        """Unit-length sentence embeddings: the mean of the token vectors, as the model was
        trained."""
        import numpy as np

        out = []
        for i in range(0, len(texts), batch):
            enc = self.tokenizer.encode_batch(texts[i : i + batch])
            ids = np.array([e.ids for e in enc], dtype=np.int64)
            mask = np.array([e.attention_mask for e in enc], dtype=np.int64)
            feed = {"input_ids": ids, "attention_mask": mask}
            if "token_type_ids" in self.inputs:
                feed["token_type_ids"] = np.zeros_like(ids)
            tokens = self.session.run(None, feed)[0]
            m = mask[:, :, None].astype(np.float32)
            v = (tokens * m).sum(axis=1) / np.maximum(m.sum(axis=1), 1e-9)
            out.append(v / np.maximum(np.linalg.norm(v, axis=1, keepdims=True), 1e-12))
        return np.concatenate(out)


# --- Text ----------------------------------------------------------------------------------------


def decode(data: bytes) -> str:
    if data.startswith((b"\xff\xfe", b"\xfe\xff")):
        return data.decode("utf-16", errors="replace")
    try:
        return data.decode("utf-8-sig")
    except UnicodeDecodeError:
        # Not UTF-8, so most likely a legacy 8-bit encoding; Latin-1 at least keeps the ASCII.
        return data.decode("latin-1")


class _HtmlText(html.parser.HTMLParser):
    SKIP = {"script", "style", "noscript", "template", "svg"}
    BLOCK = {"p", "div", "br", "li", "tr", "td", "th", "h1", "h2", "h3", "h4", "h5", "h6",
             "section", "article", "header", "footer", "title", "pre", "blockquote"}

    def __init__(self) -> None:
        super().__init__(convert_charrefs=True)
        self.parts: list[str] = []
        self.skipping = 0

    def handle_starttag(self, tag, attrs):
        if tag in self.SKIP:
            self.skipping += 1
        elif tag in self.BLOCK:
            self.parts.append("\n\n")

    def handle_endtag(self, tag):
        if tag in self.SKIP:
            self.skipping = max(0, self.skipping - 1)
        elif tag in self.BLOCK:
            self.parts.append("\n\n")

    def handle_data(self, data):
        if not self.skipping:
            self.parts.append(data)


def html_text(data: bytes) -> str:
    p = _HtmlText()
    p.feed(decode(data))
    p.close()
    return "".join(p.parts)


def pdf_text(f) -> str:
    import logging

    import pypdf

    logging.getLogger("pypdf").setLevel(logging.ERROR)
    reader = pypdf.PdfReader(f)
    if reader.is_encrypted:
        # Many PDFs are "encrypted" with an empty password just to set permission flags.
        try:
            if not reader.decrypt(""):
                raise DriverError("PDF is password protected")
        except DriverError:
            raise
        except Exception as e:
            raise DriverError(f"PDF is encrypted: {e}") from e
    parts, size = [], 0
    for page in reader.pages[:MAX_PDF_PAGES]:
        t = page.extract_text() or ""
        parts.append(t)
        size += len(t)
        if size >= MAX_TEXT_CHARS:
            break
    return "\n\n".join(parts)


class Unzipper:
    """Reads zip members, charging everything decompressed to one budget. The sizes in the
    headers are the file's claim, so they're not what's checked."""

    def __init__(self, f) -> None:
        try:
            self.zf = zipfile.ZipFile(f)
        except zipfile.BadZipFile as e:
            raise DriverError(f"bad zip: {e}") from e
        if len(self.zf.infolist()) > MAX_ZIP_MEMBERS:
            raise DriverError(f"zip has more than {MAX_ZIP_MEMBERS} members")
        self.names = self.zf.namelist()
        self.budget = MAX_UNZIP_BYTES

    def blocks(self, name: str):
        with self.zf.open(name) as member:
            while block := member.read(1 << 16):
                self.budget -= len(block)
                if self.budget < 0:
                    raise DriverError(f"decompresses to more than {MAX_UNZIP_BYTES >> 20} MiB")
                yield block

    def read(self, name: str) -> bytes:
        return b"".join(self.blocks(name))


def _reject_doctype(*_) -> None:
    # Office and OpenDocument XML never has one; refusing it rules out entity-expansion bombs.
    raise DriverError("XML has a DOCTYPE")


def xml_text(unz: Unzipper, name: str, text: set[str], para: set[str], space: set[str]) -> str:
    """Character data inside `text` elements, with a paragraph break after each `para` element
    and a space for each `space` element. Tags are "namespace-uri localname"."""
    parser = xml.parsers.expat.ParserCreate(namespace_separator=" ")
    parser.StartDoctypeDeclHandler = _reject_doctype
    parts: list[str] = []
    depth = size = 0

    def start(tag, _attrs):
        nonlocal depth
        if tag in text:
            depth += 1
        elif tag in space:
            parts.append(" ")

    def end(tag):
        nonlocal depth
        if tag in text:
            depth -= 1
        if tag in para:
            parts.append("\n\n")

    def chars(data):
        nonlocal size
        if depth:
            parts.append(data)
            size += len(data)

    parser.StartElementHandler = start
    parser.EndElementHandler = end
    parser.CharacterDataHandler = chars
    try:
        for block in unz.blocks(name):
            parser.Parse(block, False)
            if size >= MAX_TEXT_CHARS:
                break
        else:
            parser.Parse(b"", True)
    except xml.parsers.expat.ExpatError as e:
        raise DriverError(f"{name}: bad XML: {e}") from e
    return "".join(parts)


def zip_members_text(unz: Unzipper, names: list[str], extract) -> str:
    parts, size = [], 0
    for name in names:
        t = extract(name)
        parts.append(t)
        size += len(t)
        if size >= MAX_TEXT_CHARS:
            break
    return "\n\n".join(parts)


W = "http://schemas.openxmlformats.org/wordprocessingml/2006/main "
A = "http://schemas.openxmlformats.org/drawingml/2006/main "
ODF = "urn:oasis:names:tc:opendocument:xmlns:text:1.0 "


def docx_text(f) -> str:
    unz = Unzipper(f)
    if "word/document.xml" not in unz.names:
        raise DriverError("no word/document.xml")
    parts = [n for n in ("word/document.xml", "word/footnotes.xml", "word/endnotes.xml")
             if n in unz.names]
    return zip_members_text(unz, parts, lambda n: xml_text(
        unz, n, text={W + "t"}, para={W + "p"}, space={W + "tab", W + "br", W + "cr"}))


def pptx_text(f) -> str:
    unz = Unzipper(f)
    slide = re.compile(r"ppt/(?:slides/slide|notesSlides/notesSlide)\d+\.xml")
    parts = [n for n in unz.names if slide.fullmatch(n)]
    return zip_members_text(unz, parts, lambda n: xml_text(
        unz, n, text={A + "t"}, para={A + "p"}, space={A + "br"}))


def odf_text(f) -> str:
    unz = Unzipper(f)
    if "content.xml" not in unz.names:
        raise DriverError("no content.xml")
    block = {ODF + "p", ODF + "h"}
    return xml_text(unz, "content.xml", text=block, para=block,
                    space={ODF + "s", ODF + "tab", ODF + "line-break"})


def epub_text(f) -> str:
    # Chapter order doesn't change the keywords, so this skips reading the spine.
    unz = Unzipper(f)
    parts = [n for n in unz.names if n.lower().endswith((".xhtml", ".html", ".htm"))]
    return zip_members_text(unz, parts, lambda n: html_text(unz.read(n)))


def plain_text(f) -> str:
    return decode(f.read(MAX_FILE_BYTES))


OOXML = "application/vnd.openxmlformats-officedocument."
# Keep in step with the list `describe` prints at the top of this file.
EXTRACTORS = {
    "text/plain": plain_text,
    "text/markdown": plain_text,
    "text/html": lambda f: html_text(f.read(MAX_FILE_BYTES)),
    "application/pdf": pdf_text,
    OOXML + "wordprocessingml.document": docx_text,
    OOXML + "presentationml.presentation": pptx_text,
    "application/vnd.oasis.opendocument.text": odf_text,
    "application/vnd.oasis.opendocument.presentation": odf_text,
    "application/epub+zip": epub_text,
}


def extract_text(path: str, mime: str) -> str:
    extract = EXTRACTORS.get(mime)
    if extract is None:
        raise DriverError(f"can't read {mime}")
    # O_NOFOLLOW: the indexer gave us a regular file; don't follow a symlink swapped in for it.
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_CLOEXEC)
    with os.fdopen(fd, "rb") as f:
        return extract(f)[:MAX_TEXT_CHARS]


# --- Keywords ------------------------------------------------------------------------------------


def phrases(text: str) -> list[list[str]]:
    """Runs of lower-case words, split at punctuation and paragraph breaks."""
    text = URL_RE.sub(" . ", text)
    out = []
    for run in BREAK_RE.split(text):
        words = [w.lower().replace("’", "'") for w in WORD_RE.findall(run)]
        if words:
            out.append(words)
    return out


def candidates(runs: list[list[str]]) -> list[str]:
    """1 to MAX_NGRAM word phrases with no stopwords in them, the most frequent first."""
    long_doc = sum(map(len, runs)) > REPEAT_ABOVE_WORDS
    counts: collections.Counter[str] = collections.Counter()
    for words in runs:
        ok = [w not in STOPWORDS and len(w) > 1 and not w.startswith(("'", "-")) for w in words]
        for i in range(len(words)):
            for n in range(1, MAX_NGRAM + 1):
                if i + n > len(words) or not ok[i + n - 1]:
                    break
                if n == 1 and len(words[i]) < 3:
                    continue
                counts[" ".join(words[i : i + n])] += 1
    # Counter keeps first-seen order among equal counts, so ties go to the earlier phrase.
    keep = (c for c, n in counts.most_common() if n > 1 or not long_doc or " " not in c)
    return list(itertools.islice(keep, MAX_CANDIDATES))


def chunks(runs: list[list[str]]) -> list[str]:
    words = [w for run in runs for w in run]
    all_chunks = [" ".join(words[i : i + CHUNK_WORDS]) for i in range(0, len(words), CHUNK_WORDS)]
    if len(all_chunks) <= MAX_CHUNKS:
        return all_chunks
    step = len(all_chunks) / MAX_CHUNKS
    return [all_chunks[int(i * step)] for i in range(MAX_CHUNKS)]


def mmr(doc, cands, k: int, diversity: float) -> list[tuple[int, float]]:
    """Maximal marginal relevance over unit vectors. Returns (candidate index, relevance)."""
    import numpy as np

    relevance = cands @ doc
    chosen = [int(np.argmax(relevance))]
    best_overlap = cands @ cands[chosen[0]]
    while len(chosen) < min(k, len(cands)):
        score = (1 - diversity) * relevance - diversity * best_overlap
        score[chosen] = -np.inf
        nxt = int(np.argmax(score))
        chosen.append(nxt)
        best_overlap = np.maximum(best_overlap, cands @ cands[nxt])
    return [(i, float(relevance[i])) for i in chosen]


def keywords(text: str) -> list[tuple[str, float]]:
    import numpy as np

    runs = phrases(text)
    cands = candidates(runs)
    if not cands:
        return []
    embedder = Embedder()
    doc = embedder.embed(chunks(runs), batch=CHUNK_BATCH).mean(axis=0)
    doc /= max(float(np.linalg.norm(doc)), 1e-12)
    picked = mmr(doc, embedder.embed(cands), TOP_N, DIVERSITY)
    # MMR's order trades relevance against novelty; present them by relevance.
    picked.sort(key=lambda p: -p[1])
    return [(cands[i], score) for i, score in picked]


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
    # this takes a few more. If time runs out, the next start carries on from what's cached.
    download_model()


def run(db_path: str, content_id: int, path: str) -> None:
    # Read, then close: the slow part below holds no connection, so no read transaction either.
    db = open_db(db_path)
    try:
        row = db.execute("SELECT mime FROM content WHERE content_id = ?", (content_id,)).fetchone()
    finally:
        db.close()
    if row is None:
        raise DriverError(f"content {content_id} no longer exists")
    mime = row[0]

    try:
        text = extract_text(path, mime)
    except OSError as e:
        raise DriverError(f"{path}: {e.strerror or e}") from e
    found = keywords(text)

    db = open_db(db_path)
    try:
        db.execute("BEGIN IMMEDIATE")
        db.execute("DELETE FROM keywords WHERE content_id = ?", (content_id,))
        db.executemany(
            "INSERT INTO keywords (content_id, rank, keyword, score) VALUES (?, ?, ?, ?)",
            [(content_id, rank, kw, score) for rank, (kw, score) in enumerate(found, 1)],
        )
        db.execute("COMMIT")
    except sqlite3.IntegrityError as e:
        if "FOREIGN KEY" in str(e):
            raise DriverError(f"content {content_id} was removed while running") from e
        raise
    finally:
        db.close()  # rolls back anything uncommitted
    print(", ".join(kw for kw, _ in found) if found else "no keywords: no usable text")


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
