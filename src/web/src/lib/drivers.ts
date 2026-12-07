// The shapes of the driver results in /api/info's `drivers`, as src/server/drivers/*.go defines
// them. A driver not listed here is shown as raw JSON.

export interface MediaInfo {
  kind: "image" | "video" | "audio";
  width: number | null;
  height: number | null;
  created: string | null;
  latitude: number | null;
  longitude: number | null;
  altitude: number | null;
  make: string | null;
  model: string | null;
  tags: Record<string, unknown> | null;
  photo?: {
    lens: string | null;
    exposure_time: number | null;
    f_number: number | null;
    iso: number | null;
    focal_length: number | null;
    focal_length_35mm: number | null;
    exposure_bias: number | null;
    flash: number | null;
    software: string | null;
  };
  av?: {
    format: string;
    format_name: string | null;
    duration: number | null;
    bit_rate: number | null;
    title: string | null;
    artist: string | null;
    album: string | null;
    date: string | null;
    streams: MediaStream[];
    chapters: { start: number; end: number | null; title: string | null }[];
  };
}

export interface MediaStream {
  stream: number;
  type: string;
  codec: string | null;
  profile: string | null;
  bit_rate: number | null;
  language: string | null;
  title: string | null;
  width: number | null;
  height: number | null;
  frame_rate: number | null;
  hdr: string | null;
  sample_rate: number | null;
  channels: number | null;
  channel_layout: string | null;
}

export interface Ocr {
  width: number;
  height: number;
  text: string;
  lines: OcrLine[];
}

// Pixels of the upright image, in the space of Ocr's width x height.
export interface OcrLine {
  text: string;
  score: number;
  x: number; // axis-aligned bounding box
  y: number;
  w: number;
  h: number;
  quad: [number, number][] | null; // the text's own outline: top-left first, clockwise
}

export type ScoredTerms = { tag?: string; keyword?: string; score: number }[];
