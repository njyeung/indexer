# image_tags driver

Tags photos with a few words for what's in them, such as `concert, stage, crowd` or
`laptop, desk, computer`. It stores up to 6 tags per photo in `image_tags(content_id, rank, tag,
score)`. A photo where nothing fits, such as a black frame, gets none. It also keeps each photo's
embedding in `image_tags_embedding`, so text-to-photo search can be added later without
reprocessing everything.

It reads JPEG, PNG, GIF, WebP, BMP, TIFF, HEIC/HEIF and AVIF.

## How it works

It uses [SigLIP](https://huggingface.co/google/siglip-base-patch16-224) for zero-shot tagging. The
photo and each tag in `TAGS` are embedded into the same space, and SigLIP scores every pair on its
own, so a photo can match several tags or none. `score` is SigLIP's logit: 0 is a 50% match,
correct tags mostly land between -6 and 0, and anything below -8 is dropped.

Each photo takes about 0.7 s on one core. Only the 4-bit vision model runs per photo, peaking at
about 200 MB, and four runs at once peaked at 665 MB in a 1G cgroup. Large JPEGs are decoded at
reduced scale. Other formats over 50 megapixels are refused.

## Deploying

This works the same way as the [keywords driver](../keywords/README.md). The host needs only uv,
either on `PATH` or in `~/.local/bin`. `describe` is answered by the shell, and `init` installs the
environment and downloads the model (about 200 MB, checked against pinned SHA-256s). The model goes
in `~/.cache/indexer-image-tags/<key>/`, or under `$IMAGE_TAGS_MODEL_DIR`.

The tag list is embedded once, which takes about 10 s on 12 cores and 30 s on one. The first `run`
does it, while any others wait on a lock, and the result is cached next to the model. To do the
download and the embedding ahead of time:

```sh
/usr/local/libexec/indexer/drivers/image_tags setup
```

## Changing the tags

Edit `TAGS` and rebuild. The new list is embedded on the next run. Photos already tagged keep their
old tags, because raising the driver version doesn't reprocess content.

Tags that look alike get confused. On a test photo of a wedding in a church, it suggested both
`church` and `mosque`. Removing near-duplicates from the list helps more than tuning the
thresholds.
