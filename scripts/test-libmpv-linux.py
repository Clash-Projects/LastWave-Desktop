#!/usr/bin/env python3
"""Exercise the packaged library without an audio server or display."""

import ctypes as c
import math
from pathlib import Path
import struct
import sys
import tempfile
import time
import wave


class Event(c.Structure):
    _fields_ = [("event_id", c.c_int), ("error", c.c_int),
                ("reply_userdata", c.c_uint64), ("data", c.c_void_p)]


class EndFile(c.Structure):
    _fields_ = [("reason", c.c_int), ("error", c.c_int)]


def smoke_test(library, source):
    lib = c.CDLL(str(library))
    lib.mpv_create.restype = c.c_void_p
    lib.mpv_set_option_string.argtypes = [c.c_void_p, c.c_char_p, c.c_char_p]
    lib.mpv_initialize.argtypes = [c.c_void_p]
    lib.mpv_command.argtypes = [c.c_void_p, c.POINTER(c.c_char_p)]
    lib.mpv_wait_event.argtypes = [c.c_void_p, c.c_double]
    lib.mpv_wait_event.restype = c.POINTER(Event)
    lib.mpv_terminate_destroy.argtypes = [c.c_void_p]
    lib.mpv_error_string.argtypes = [c.c_int]
    lib.mpv_error_string.restype = c.c_char_p

    def check(result):
        if result < 0:
            raise RuntimeError(lib.mpv_error_string(result).decode())

    ctx = lib.mpv_create()
    if not ctx:
        raise RuntimeError("mpv_create failed")
    try:
        for key, value in {
            "config": "no", "vid": "no", "vo": "null",
            "ao": "null", "idle": "yes", "terminal": "yes", "speed": "1.25",
            "af": "scaletempo,lavfi=[equalizer=f=1000:t=q:w=1:g=3,aresample=48000]",
        }.items():
            result = lib.mpv_set_option_string(ctx, key.encode(), value.encode())
            if result < 0:
                raise RuntimeError(f"Option {key}={value}: {lib.mpv_error_string(result).decode()}")
        check(lib.mpv_initialize(ctx))
        check(lib.mpv_command(ctx, (c.c_char_p * 3)(b"loadfile", str(source).encode(), None)))
        deadline = time.monotonic() + 20
        loaded = False
        while time.monotonic() < deadline:
            event = lib.mpv_wait_event(ctx, 0.1).contents
            if event.event_id == 8:  # MPV_EVENT_FILE_LOADED
                loaded = True
            if event.event_id == 7:  # MPV_EVENT_END_FILE
                end = c.cast(event.data, c.POINTER(EndFile)).contents
                check(end.error)
                if not loaded or end.reason != 0:
                    raise RuntimeError(f"Playback ended unexpectedly: reason={end.reason}")
                print(f"PASS: {source.name}: decode, EQ, resampling, speed and EOF")
                return
        raise RuntimeError("Timed out waiting for playback EOF")
    finally:
        lib.mpv_terminate_destroy(ctx)


if __name__ == "__main__":
    library = Path(sys.argv[1]).resolve()
    with tempfile.TemporaryDirectory(prefix="lastwave-audio-smoke-") as temp:
        source = Path(temp) / "tone.wav"
        with wave.open(str(source), "wb") as wav:
            wav.setparams((1, 2, 44100, 0, "NONE", "not compressed"))
            wav.writeframes(b"".join(
                struct.pack("<h", int(4000 * math.sin(2 * math.pi * 440 * i / 44100)))
                for i in range(44100)
            ))
        for source in [source, *(Path(arg).resolve() for arg in sys.argv[2:])]:
            smoke_test(library, source)
