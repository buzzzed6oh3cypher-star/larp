"""Overlap sampled CPU submissions with exact Larp title-frame intervals."""
import argparse
import json
import re
from pathlib import Path

from frame_capture_report import load_capture, summarize

STAGES = ("lock", "plan", "blocked", "sweep", "begin", "ask_once", "steps",
          "preludes", "flush", "snapshots", "pieces_send", "texture_send",
          "small_send", "card_before", "execute", "after", "sync")
ANSI = re.compile(r"\x1b\[[0-9;]*m")
PREFIX = "larp_gpu::submitzones::spikes: "
RECORD = re.compile(
    r"submission spike begin_qpc=(\d+) end_qpc=(\d+) qpc_frequency_hz=(\d+) "
    r"submission=(\d+) lists=(\d+) queue=(\d+) own=(true|false) late=(true|false) "
    r"stage_ticks=\[([0-9, ]+)\]\s*$")
WINDOW = re.compile(
    r"submission spike window threshold_ms=(\d+) seen=(\d+) retained=(\d+) "
    r"busy_drops=(\d+) clock_drops=(\d+)\s*$")


def parse(lines, hz):
    samples = []
    windows = []
    for line in lines:
        line = ANSI.sub("", line)
        if PREFIX not in line:
            continue
        line = line.split(PREFIX, 1)[1].strip()
        if line.startswith("submission spike begin_qpc="):
            m = RECORD.fullmatch(line)
            if not m:
                raise ValueError("malformed submission spike record")
            begin, end, freq, number, lists, queue = map(int, m.groups()[:6])
            ticks = tuple(map(int, m[9].split(",")))
            if (freq != hz or begin >= end or len(ticks) != len(STAGES)
                    or sum(ticks) != end - begin):
                raise ValueError("invalid submission stage span or clock")
            samples.append(dict(begin_qpc=begin, end_qpc=end, submission=number,
                                lists=lists, queue=queue, own=m[7] == "true",
                                late=m[8] == "true", stage_ticks=ticks))
        elif line.startswith("submission spike window "):
            m = WINDOW.fullmatch(line)
            if not m:
                raise ValueError("malformed submission spike window")
            threshold, seen, retained, busy, clock = map(int, m.groups())
            if not 1 <= threshold <= 1000 or retained > min(seen, 16):
                raise ValueError("invalid window counters")
            windows.append(dict(threshold_ms=threshold, seen=seen, retained=retained,
                                busy_drops=busy, clock_drops=clock))
    if sum(w["retained"] for w in windows) != len(samples):
        raise ValueError("log window/sample count mismatch; check truncated log")
    return samples, windows


def correlate(timestamps, hz, samples, start, end, top=20):
    result = summarize(timestamps, hz, start, end)
    frames = sorted(((b-a, a, b) for a, b in zip(timestamps, timestamps[1:])
                     if start <= a < b < end), reverse=True)[:top]
    matches = []
    for span, a, b in frames:
        hits = []
        for s in samples:
            overlap = min(b, s["end_qpc"]) - max(a, s["begin_qpc"])
            if overlap <= 0:
                continue
            stages = sorted(zip(STAGES, s["stage_ticks"]),
                            key=lambda kv: kv[1], reverse=True)
            hits.append({**s, "total_ms": 1000*(s["end_qpc"]-s["begin_qpc"])/hz,
                         "overlap_ms": 1000*overlap/hz,
                         "stage_ms_whole_submission": {k: 1000*v/hz for k, v in stages}})
        hits.sort(key=lambda x: x["overlap_ms"], reverse=True)
        matches.append(dict(begin_qpc=a, end_qpc=b, frame_ms=1000*span/hz,
                            overlapping_samples=hits))
    return dict(title=result, slow_intervals=matches,
                intervals_with_overlap=sum(bool(f["overlapping_samples"]) for f in matches),
                limitation="Overlap is not causality. Stage durations describe the entire "
                           "submission, not the part inside the frame. Unreported stages/"
                           "submissions are unknown; durations may overlap between threads.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("log", type=Path)
    parser.add_argument("capture", type=Path)
    parser.add_argument("--stream", type=int)
    parser.add_argument("--start-qpc", type=int, required=True)
    parser.add_argument("--end-qpc", type=int, required=True)
    parser.add_argument("--top", type=int, default=20)
    args = parser.parse_args()
    try:
        hz, streams = load_capture(args.capture)
        stream = args.stream
        if stream is None and len(streams) == 1:
            stream = next(iter(streams))
        if stream not in streams:
            raise ValueError("select an existing --stream when multiple are present")
        if not 1 <= args.top <= 1000:
            raise ValueError("--top must be 1..1000")
        with args.log.open(encoding="utf-8-sig", errors="replace") as source:
            samples, windows = parse(source, hz)
        if not windows:
            raise ValueError("no complete submission spike reporting windows")
        report = correlate(streams[stream], hz, samples, args.start_qpc,
                           args.end_qpc, args.top)
        report["stream"] = stream
        report["log_windows_all_session"] = {
            "windows": len(windows),
            **{k: sum(w[k] for w in windows)
               for k in ("seen", "retained", "busy_drops", "clock_drops")},
        }
        print(json.dumps(report, indent=2))
    except (OSError, ValueError) as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
