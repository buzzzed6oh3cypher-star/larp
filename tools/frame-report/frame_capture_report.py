"""Compute exact slow-tail FPS from Larp title-frame QPC timestamps."""

import argparse
import json
import struct
from pathlib import Path

HEADER = struct.Struct("<8sQ")
ROW = struct.Struct("<Qq")
MAGIC = b"LARPFT01"


def load_capture(path):
    streams = {}
    with path.open("rb") as source:
        header = source.read(HEADER.size)
        if len(header) != HEADER.size:
            raise ValueError("incomplete capture header")
        magic, frequency = HEADER.unpack(header)
        if magic != MAGIC or frequency == 0:
            raise ValueError("invalid capture header")
        while row := source.read(ROW.size):
            if len(row) != ROW.size:
                raise ValueError("truncated capture record; do not report as complete")
            stream, tick = ROW.unpack(row)
            timestamps = streams.setdefault(stream, [])
            if tick < 0 or (timestamps and tick <= timestamps[-1]):
                raise ValueError(f"non-increasing or invalid QPC in stream {stream}")
            timestamps.append(tick)
    if not streams:
        raise ValueError("capture contains no title-frame samples")
    return frequency, streams


def summarize(timestamps, frequency, start=None, end=None):
    if frequency <= 0:
        raise ValueError("invalid QPC frequency")
    if start is not None and end is not None and start >= end:
        raise ValueError("start must precede end")
    # Only intervals whose two endpoints lie inside the selected phase.
    selected = [tick for tick in timestamps
                if (start is None or tick >= start) and (end is None or tick < end)]
    ticks = [b - a for a, b in zip(selected, selected[1:])]
    if not ticks or min(ticks) <= 0:
        raise ValueError("need at least two increasing timestamps inside the window")
    count = len(ticks)
    slow = sorted(ticks, reverse=True)
    one = (count + 99) // 100
    tenth = (count + 999) // 1000

    def low(n):
        return frequency * n / sum(slow[:n])

    return {
        "metric": "title-frame arrival intervals (not displayed-frame FPS)",
        "qpc_frequency_hz": frequency,
        "first_qpc": selected[0],
        "last_qpc": selected[-1],
        "timestamps": len(selected),
        "intervals": count,
        "duration_seconds": sum(ticks) / frequency,
        "average_fps": frequency * count / sum(ticks),
        "one_percent_low_fps": low(one),
        "one_percent_tail_intervals": one,
        "point_one_percent_low_fps": low(tenth),
        "point_one_percent_tail_intervals": tenth,
        "maximum_frame_ms": 1000 * slow[0] / frequency,
        "intervals_over_33_333_ms": sum(tick * 30 > frequency for tick in ticks),
        "intervals_over_100_ms": sum(tick * 10 > frequency for tick in ticks),
        "short_sample_warning": count < 1000,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("capture", type=Path)
    parser.add_argument("--stream", type=int, help="presenter stream ID; required if multiple")
    parser.add_argument("--start-qpc", type=int, help="inclusive phase boundary in QPC ticks")
    parser.add_argument("--end-qpc", type=int, help="exclusive phase boundary in QPC ticks")
    parser.add_argument("--list-streams", action="store_true")
    args = parser.parse_args()
    try:
        frequency, streams = load_capture(args.capture)
        if args.list_streams:
            print(json.dumps({
                "qpc_frequency_hz": frequency,
                "streams": [
                    {"id": stream, "timestamps": len(ticks),
                     "first_qpc": ticks[0], "last_qpc": ticks[-1]}
                    for stream, ticks in streams.items()
                ],
            }, indent=2))
            return
        stream = args.stream
        if stream is None:
            if len(streams) != 1:
                raise ValueError("multiple presenter streams; use --list-streams and --stream")
            stream = next(iter(streams))
        if stream not in streams:
            raise ValueError(f"unknown presenter stream {stream}")
        result = summarize(streams[stream], frequency, args.start_qpc, args.end_qpc)
        print(json.dumps({"stream": stream, **result}, indent=2))
    except (OSError, ValueError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
