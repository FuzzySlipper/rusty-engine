#!/usr/bin/env python3
"""Switches windows a lot around a running game, on Windows, and says what
that did to it.

The game is any Engine product in its desktop window with --live-debug: one
already running (`--origin`), or one this starts with `rusty dev start` and
stops again (`--project`). The switching is real Alt+Tab, sent as key presses
(SendInput): `SetForegroundWindow` takes another way through Windows. Which
window is in front is read all the time, so a switch that did not happen is
counted as such and never passes for a clean one.

Steps (`--only` picks some):
- load: back and forth from the moment the window opens (`--project` only).
- front: the game left in front, for comparison with the rest.
- cover, beside: away for `--away` seconds to a window that covers the game,
  and to a small one.
- gpu: the same to a browser window that draws with the graphics card.
- rapid: `--switches` switches at uneven intervals, some shorter than a frame.
- keys: the other ways out: the Windows key, Win+D, the window's minimize command.
- minimized: minimized for `--away` seconds, and back by Alt+Tab.
- taskbar: minimized and brought back by clicks on the game's button in the
  taskbar, ten times. Not for a full-screen game, which covers the taskbar.
- drag: the window moved by its title bar and resized by a corner, the button
  held for `DRAG_S` seconds each. Only for a windowed game.
- held: away while W, a mouse button and the pointer lock are held.
- text: away from a text field with a word half typed.

For each it reports what the window did (`engine.renderer`, with the stages of
the slowest frames and the time since the last switch), the game's steps
against the clock (`engine.time`), its processor and graphics time, memory,
handles and threads, the output device's sound level, what the UI page heard
of the keys, and the lines the game's log gained. A game that died, was
started again, hangs or lost its graphics device fails the run, and so does a
renderer setting (DLSS, ray-traced light) that was given up on the way.

Run it on the Windows desktop itself, not over SSH, with Python 3.11 or later
and nothing else. A desktop that others use takes a desktop lease first.

usage: switching.py --out <new dir> (--project <dir> [--window-ui servo|chromium] [--runtime <desktop pack>] | --origin <url> [--log <file>])
         [--mode fullscreen|maximized|windowed] [--say <debug command>]... [--busy <debug command>]...
         [--away <s>] [--switches <n>] [--seed <n>] [--partner <window title>] [--free] [--only step,...]

The steps begin in the played game: the options menu closed and the pointer
held, which a click in the middle asks for. Leaving then opens the options
menu, and the game stands. With `--free` nothing is clicked, and the world
goes on while the player is away.
"""
import argparse
import collections
import ctypes
import json
import math
import os
import random
import re
import statistics
import struct
import subprocess
import sys
import tempfile
import threading
import time
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import check as green_path  # noqa: E402

STEPS = ['load', 'front', 'cover', 'beside', 'gpu', 'rapid', 'keys', 'minimized', 'taskbar', 'drag', 'held', 'text']
# Pauses between rapid switches, in ms: two are shorter than a frame at 60 Hz.
RAPID_MS = (0, 10, 20, 35, 60, 100, 180, 300, 500)
# How long Windows may take to bring the other window to the front.
SWITCH_S = 1.5
# What counts as a stop in the picture, in ms, and how long after a return
# stops are put down to it.
STOP_MS = 100
AFTER_S = 5
# How long `drag` holds the title bar and the corner, and the longest gap between two pictures it lets pass.
DRAG_S = 3
DRAG_GAP_MS = 500
# How often `taskbar` minimizes the game and brings it back.
TASKBAR_TIMES = 10
# The most the view may turn, in degrees, by a pointer that moved over another window.
MOST_TURNED = 2
# A frame with a stage this long, in ms, is listed with its stages.
SLOW_STAGE_MS = 30
BAD_LINES = re.compile(r'panicked|exited unexpectedly|device (is |was )?lost|lost device|was held up|aborting|'
                       r'\berror\b|\bwarn', re.I)

green_path.KEYS.update({'Super_L': ('Super_L', 125, 0x5B)})
green_path.EXTENDED_VK.add(0x5B)


# ---------------------------------------------------------------- Windows

if sys.platform == 'win32':
    from ctypes import wintypes as w
    user32 = ctypes.WinDLL('user32', use_last_error=True)
    kernel32 = ctypes.WinDLL('kernel32', use_last_error=True)
    gdi32 = ctypes.WinDLL('gdi32')
    psapi = ctypes.WinDLL('psapi')
    HANDLE = ctypes.c_void_p
    WALK = ctypes.WINFUNCTYPE(w.BOOL, HANDLE, w.LPARAM)
    PROC = ctypes.WINFUNCTYPE(ctypes.c_ssize_t, HANDLE, w.UINT, ctypes.c_size_t, ctypes.c_ssize_t)
    user32.GetForegroundWindow.restype = user32.WindowFromPoint.restype = HANDLE
    user32.WindowFromPoint.argtypes = [w.POINT]
    for name in ('IsWindow', 'IsWindowVisible', 'IsHungAppWindow', 'IsIconic', 'SetForegroundWindow', 'UpdateWindow'):
        getattr(user32, name).argtypes = [HANDLE]
    user32.GetWindowTextW.argtypes = [HANDLE, w.LPWSTR, ctypes.c_int]
    user32.GetClassNameW.argtypes = [HANDLE, w.LPWSTR, ctypes.c_int]
    user32.GetWindowThreadProcessId.argtypes = [HANDLE, ctypes.POINTER(w.DWORD)]
    user32.EnumWindows.argtypes = [WALK, w.LPARAM]
    user32.PostMessageW.argtypes = [HANDLE, w.UINT, ctypes.c_size_t, ctypes.c_ssize_t]
    user32.DefWindowProcW.argtypes = [HANDLE, w.UINT, ctypes.c_size_t, ctypes.c_ssize_t]
    user32.DefWindowProcW.restype = ctypes.c_ssize_t
    user32.GetWindowRect.argtypes = [HANDLE, ctypes.POINTER(w.RECT)]
    user32.CreateWindowExW.restype = HANDLE
    user32.CreateWindowExW.argtypes = [w.DWORD, w.LPCWSTR, w.LPCWSTR, w.DWORD, ctypes.c_int, ctypes.c_int,
                                       ctypes.c_int, ctypes.c_int, HANDLE, HANDLE, HANDLE, HANDLE]
    user32.GetDC.restype = HANDLE
    user32.GetDC.argtypes = [HANDLE]
    user32.ReleaseDC.argtypes = [HANDLE, HANDLE]
    kernel32.OpenProcess.restype = HANDLE
    kernel32.CloseHandle.argtypes = [HANDLE]
    kernel32.CreateToolhelp32Snapshot.restype = HANDLE
    user32.SetProcessDPIAware()


def now():
    """Unix time in seconds, to the microsecond: time.time() ticks every 15 ms before Python 3.13."""
    stamp = ctypes.c_uint64()
    kernel32.GetSystemTimePreciseAsFileTime(ctypes.byref(stamp))
    return stamp.value / 1e7 - 11644473600


def title_of(window):
    text = ctypes.create_unicode_buffer(200)
    user32.GetWindowTextW(window, text, 200)
    return text.value


def pid_of(window):
    pid = w.DWORD()
    user32.GetWindowThreadProcessId(window, ctypes.byref(pid))
    return pid.value


def program_of(pid):
    """The file name of the program a process runs."""
    process = HANDLE(kernel32.OpenProcess(0x1000, False, pid))
    path, length = ctypes.create_unicode_buffer(1024), w.DWORD(1024)
    kernel32.QueryFullProcessImageNameW(process, 0, path, ctypes.byref(length))
    kernel32.CloseHandle(process)
    return os.path.basename(path.value)


def windows():
    found = []

    def see(window, _):
        if user32.IsWindowVisible(window) and title_of(window):
            found.append(window)
        return True
    user32.EnumWindows(WALK(see), 0)
    return found


def processes():
    """Every process: its id, parent, thread count and program name."""
    class Entry(ctypes.Structure):
        _fields_ = [('size', w.DWORD), ('use', w.DWORD), ('pid', w.DWORD), ('heap', ctypes.c_size_t),
                    ('module', w.DWORD), ('threads', w.DWORD), ('parent', w.DWORD), ('priority', w.LONG),
                    ('flags', w.DWORD), ('exe', w.WCHAR * 260)]
    snapshot = HANDLE(kernel32.CreateToolhelp32Snapshot(2, 0))
    entry = Entry()
    entry.size = ctypes.sizeof(entry)
    found, more = {}, kernel32.Process32FirstW(snapshot, ctypes.byref(entry))
    while more:
        found[entry.pid] = (entry.parent, entry.threads, entry.exe)
        more = kernel32.Process32NextW(snapshot, ctypes.byref(entry))
    kernel32.CloseHandle(snapshot)
    return found


def family(pid, table):
    ours = {pid}
    while True:
        more = {child for child, (parent, _, _) in table.items() if parent in ours} - ours
        if not more:
            return ours
        ours |= more


class Counters(ctypes.Structure):
    _fields_ = [('size', ctypes.c_uint32), ('faults', ctypes.c_uint32)] + [
        (name, ctypes.c_size_t) for name in ('peak_working', 'working', 'peak_paged', 'paged', 'peak_nonpaged',
                                             'nonpaged', 'pagefile', 'peak_pagefile', 'private')]


def usage(pid):
    """What a game and the processes under it hold: processor seconds, private memory, handles, threads, GDI and USER objects."""
    table = processes()
    total = collections.Counter()
    for one in family(pid, table):
        process = HANDLE(kernel32.OpenProcess(0x0400 | 0x0010, False, one))
        if not process.value:
            continue
        times = [ctypes.c_uint64() for _ in range(4)]
        kernel32.GetProcessTimes(process, *(ctypes.byref(each) for each in times))
        memory = Counters()
        memory.size = ctypes.sizeof(memory)
        psapi.GetProcessMemoryInfo(process, ctypes.byref(memory), memory.size)
        handles = w.DWORD()
        kernel32.GetProcessHandleCount(process, ctypes.byref(handles))
        total.update(cpu=(times[2].value + times[3].value) / 1e7, private_mb=memory.private / 2 ** 20,
                     handles=handles.value, threads=table[one][1],
                     gdi=user32.GetGuiResources(process, 0), user=user32.GetGuiResources(process, 1))
        kernel32.CloseHandle(process)
    return dict(total)


class GraphicsCounters:
    """The graphics card's time and memory a process takes, as Task Manager reads them."""

    class Item(ctypes.Structure):
        _fields_ = [('name', ctypes.c_wchar_p), ('status', ctypes.c_uint32), ('value', ctypes.c_double)]

    def __init__(self):
        self.pdh = ctypes.WinDLL('pdh')
        self.query, self.counters = HANDLE(), {}
        self.pdh.PdhOpenQueryW(None, 0, ctypes.byref(self.query))
        for name, path in (('busy', r'\GPU Engine(*)\Utilization Percentage'),
                           ('memory', r'\GPU Process Memory(*)\Dedicated Usage')):
            counter = HANDLE()
            self.pdh.PdhAddEnglishCounterW(self.query, path, 0, ctypes.byref(counter))
            self.counters[name] = counter
        self.pdh.PdhCollectQueryData(self.query)

    def values(self, name):
        size, count = w.DWORD(0), w.DWORD(0)
        read = self.pdh.PdhGetFormattedCounterArrayW
        read(self.counters[name], 0x200, ctypes.byref(size), ctypes.byref(count), None)
        if not size.value:
            return []
        buffer = ctypes.create_string_buffer(size.value)
        if read(self.counters[name], 0x200, ctypes.byref(size), ctypes.byref(count), buffer):
            return []
        items = ctypes.cast(buffer, ctypes.POINTER(self.Item))
        return [(items[n].name, items[n].value) for n in range(count.value)]

    def read(self, pids):
        """The busiest engine's share in percent, for `pids` and for all, and the memory of `pids` in MB."""
        self.pdh.PdhCollectQueryData(self.query)
        ours, everyone, memory = collections.Counter(), collections.Counter(), 0
        for name, value in self.values('busy'):
            match = re.match(r'pid_(\d+)_(luid.*?_phys_\d+_eng_\d+)', name)
            if match:
                everyone[match[2]] += value
                if int(match[1]) in pids:
                    ours[match[2]] += value
        for name, value in self.values('memory'):
            match = re.match(r'pid_(\d+)_', name)
            if match and int(match[1]) in pids:
                memory += value
        return {'gpu': max(ours.values(), default=0.0), 'gpu_all': max(everyone.values(), default=0.0),
                'vram_mb': memory / 2 ** 20}


class SoundLevel:
    """How loud the default output device plays, 0 to 1; None without one."""

    def __init__(self):
        self.meter = None
        ole32 = ctypes.OleDLL('ole32')
        ole32.CoInitializeEx(None, 0)

        def guid(text):
            raw = ctypes.create_string_buffer(16)
            ole32.CLSIDFromString(ctypes.c_wchar_p(text), raw)
            return raw
        try:
            devices, device, meter = HANDLE(), HANDLE(), HANDLE()
            ole32.CoCreateInstance(guid('{BCDE0395-E52F-467C-8E3D-C4579291692E}'), None, 1,
                                   guid('{A95664D2-9614-4F35-A746-DE8DB63617E6}'), ctypes.byref(devices))
            self.call(devices, 4, ctypes.c_int(0), ctypes.c_int(0), ctypes.pointer(device))
            self.call(device, 3, guid('{C02216F6-8C67-4B5B-9D00-D008E73E0064}'), w.DWORD(1), None, ctypes.pointer(meter))
            self.meter = meter
        except OSError:
            pass

    @staticmethod
    def call(thing, slot, *args):
        table = ctypes.cast(thing, ctypes.POINTER(ctypes.POINTER(HANDLE)))[0]
        return ctypes.WINFUNCTYPE(ctypes.HRESULT, HANDLE, *(type(a) if a is not None else HANDLE for a in args))(
            table[slot])(thing, *args)

    def read(self):
        if not self.meter:
            return None
        peak = ctypes.c_float()
        try:
            self.call(self.meter, 3, ctypes.pointer(peak))
        except OSError:
            return None
        return peak.value


def picture(path=None):
    """The screen's brightness, how much it varies, and its small picture (kept at `path` as PNG)."""
    width, height = user32.GetSystemMetrics(0), user32.GetSystemMetrics(1)
    small = (640, max(1, 640 * height // width))
    screen = HANDLE(user32.GetDC(None))
    for name in ('CreateCompatibleDC', 'CreateCompatibleBitmap', 'SelectObject'):
        getattr(gdi32, name).restype = HANDLE
    memory = HANDLE(gdi32.CreateCompatibleDC(screen))
    bitmap = HANDLE(gdi32.CreateCompatibleBitmap(screen, *small))
    gdi32.SelectObject(memory, bitmap)
    gdi32.SetStretchBltMode(memory, 3)
    gdi32.StretchBlt(memory, 0, 0, *small, screen, 0, 0, width, height, 0x00CC0020)
    header = ctypes.create_string_buffer(struct.pack('<IiiHHIIiiII', 40, small[0], -small[1], 1, 32, 0, 0, 0, 0, 0, 0))
    pixels = ctypes.create_string_buffer(small[0] * small[1] * 4)
    gdi32.GetDIBits(memory, bitmap, 0, small[1], pixels, header, 0)
    gdi32.DeleteObject(bitmap)
    gdi32.DeleteDC(memory)
    user32.ReleaseDC(None, screen)
    raw = pixels.raw
    if path:
        rows = b''.join(b'\0' + bytes(byte for x in range(small[0]) for byte in
                                      raw[(y * small[0] + x) * 4:(y * small[0] + x) * 4 + 3][::-1])
                        for y in range(small[1]))

        def chunk(kind, body):
            return struct.pack('>I', len(body)) + kind + body + struct.pack('>I', zlib.crc32(kind + body))
        with open(path, 'wb') as out:
            out.write(b'\x89PNG\r\n\x1a\n' + chunk(b'IHDR', struct.pack('>IIBBBBB', *small, 8, 2, 0, 0, 0))
                      + chunk(b'IDAT', zlib.compress(rows)) + chunk(b'IEND', b''))
    green = raw[1::4 * 7]
    return {'brightness': round(statistics.fmean(green), 1), 'spread': round(statistics.pstdev(green), 1)}


def pointer():
    """Whether the pointer shows, and whether it is kept inside a rectangle smaller than the screen."""
    class Info(ctypes.Structure):
        _fields_ = [('size', w.DWORD), ('flags', w.DWORD), ('cursor', HANDLE), ('at', w.POINT)]
    info, clip = Info(), w.RECT()
    info.size = ctypes.sizeof(info)
    user32.GetCursorInfo(ctypes.byref(info))
    user32.GetClipCursor(ctypes.byref(clip))
    whole = (user32.GetSystemMetrics(78), user32.GetSystemMetrics(79))
    return {'shows': bool(info.flags & 1), 'kept': (clip.right - clip.left, clip.bottom - clip.top) != whole}


# ---------------------------------------------------------------- the other window

def other_window(kind, title):
    """The window switched to, in a process of its own: `cover` maximized, `beside` small. It prints the keys it gets."""
    class Class(ctypes.Structure):
        _fields_ = [('style', w.UINT), ('proc', PROC), ('extra', ctypes.c_int), ('window_extra', ctypes.c_int),
                    ('instance', HANDLE), ('icon', HANDLE), ('cursor', HANDLE), ('brush', HANDLE),
                    ('menu', w.LPCWSTR), ('name', w.LPCWSTR)]

    def handle(window, message, wide, long):
        if message in (0x100, 0x101, 0x104, 0x105):
            print(json.dumps({'at': now(), 'down': message in (0x100, 0x104), 'key': wide}), flush=True)
            return 0
        if message == 2:
            user32.PostQuitMessage(0)
            return 0
        return user32.DefWindowProcW(window, message, wide, long)
    keep = PROC(handle)
    gdi32.CreateSolidBrush.restype = HANDLE
    cls = Class(3, keep, 0, 0, None, None, None, gdi32.CreateSolidBrush(0x00604020), None, 'rusty-switching')
    user32.RegisterClassW(ctypes.byref(cls))
    window = user32.CreateWindowExW(0, 'rusty-switching', title, 0x00CF0000, 60, 60, 520, 360, None, None, None, None)
    user32.ShowWindow(HANDLE(window), 3 if kind == 'cover' else 1)
    message = w.MSG()
    while user32.GetMessageW(ctypes.byref(message), None, 0, 0) > 0:
        user32.TranslateMessage(ctypes.byref(message))
        user32.DispatchMessageW(ctypes.byref(message))


# A page that keeps the graphics card busy, as a video or another game does.
GPU_PAGE = '''<!doctype html><title>%s</title><style>body{margin:0;background:#000}canvas{width:100vw;height:100vh}</style>
<canvas id=c></canvas><script>
const c=document.getElementById('c');c.width=1920;c.height=1080;const g=c.getContext('webgl');
const s=(t,x)=>{const o=g.createShader(t);g.shaderSource(o,x);g.compileShader(o);return o};const p=g.createProgram();
g.attachShader(p,s(g.VERTEX_SHADER,'attribute vec2 a;void main(){gl_Position=vec4(a,0,1);}'));
g.attachShader(p,s(g.FRAGMENT_SHADER,`precision highp float;uniform float t;void main(){vec2 z=gl_FragCoord.xy/540.-vec2(1.8,1.),k=z;
float n=0.;for(int i=0;i<160;i++){z=vec2(z.x*z.x-z.y*z.y,2.*z.x*z.y)+k*(.7+.2*sin(t));n+=exp(-dot(z,z));}gl_FragColor=vec4(fract(n*.1),fract(n*.13),fract(n*.17),1);}`));
g.linkProgram(p);g.useProgram(p);g.bindBuffer(g.ARRAY_BUFFER,g.createBuffer());
g.bufferData(g.ARRAY_BUFFER,new Float32Array([-1,-1,3,-1,-1,3]),g.STATIC_DRAW);g.enableVertexAttribArray(0);g.vertexAttribPointer(0,2,g.FLOAT,false,0,0);
const u=g.getUniformLocation(p,'t');(function f(t){g.uniform1f(u,t/900);g.drawArrays(g.TRIANGLES,0,3);requestAnimationFrame(f)})(0);
</script>'''


# What the page hears while the switching goes on.
PAGE_EARS = '''(() => { if (window.__switching) return "there"; const heard = window.__switching = [];
const say = (kind, more) => { if (heard.length < 5000) heard.push({ at: Date.now(), kind, ...more }); };
for (const kind of ["keydown", "keyup"]) addEventListener(kind, (e) => say(kind, { code: e.code, alt: e.altKey, repeat: e.repeat }), true);
for (const kind of ["pointerdown", "pointerup"]) addEventListener(kind, (e) => say(kind, { button: e.button }), true);
for (const kind of ["blur", "focus"]) addEventListener(kind, (e) => { if (e.target === window) say(kind, {}); });
document.addEventListener("pointerlockchange", () => say("lock", { held: !!document.pointerLockElement }));
return "listening"; })()'''
# Whether the page holds the pointer, and whether the Engine's options menu is open over the game.
PAGE_STATE = '''({ held: !!document.pointerLockElement,
menu: [...document.querySelectorAll(".rusty-options-overlay")].some((one) => !one.hidden),
button: !!document.elementFromPoint(innerWidth / 2, innerHeight / 2)?.closest("button, a, input, select, [role]") })'''


# The taskbar draws its own buttons, so only UI Automation knows where they are.
TASKBAR_BUTTONS = '''
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
$ui = [System.Windows.Automation.AutomationElement]
$bar = $ui::RootElement.FindFirst('Children', (New-Object System.Windows.Automation.PropertyCondition($ui::ClassNameProperty, 'Shell_TrayWnd')))
$buttons = $bar.FindAll('Descendants', (New-Object System.Windows.Automation.PropertyCondition($ui::ControlTypeProperty, [System.Windows.Automation.ControlType]::Button)))
$found = foreach ($button in $buttons) { $at = $button.Current.BoundingRectangle; @{ name = $button.Current.Name; app = $button.Current.AutomationId; x = $at.X + $at.Width / 2; y = $at.Y + $at.Height / 2 } }
ConvertTo-Json -Compress @($found)
'''


# ---------------------------------------------------------------- the check

class Game:
    """The product, its window and its process."""

    def __init__(self, args):
        self.args, self.session = args, None
        self.runtime = green_path.Runtime(argparse.Namespace(origin=args.origin, title=args.title), dict(os.environ))
        self.log, self.window, self.pid = args.log, None, None

    def start(self):
        if self.args.origin:
            return
        rusty = os.path.join(self.args.runtime, 'bin', 'rusty.exe') if self.args.runtime else 'rusty'
        command = [rusty, 'dev', 'start', '--label', self.args.label, '--output', 'window',
                   '--window-ui', self.args.window_ui, '--live-debug']
        if self.args.runtime:
            command += ['--runtime', self.args.runtime]
        out = subprocess.run(command, cwd=self.args.project, capture_output=True, text=True, timeout=600,
                             stdin=subprocess.DEVNULL)
        text = out.stdout + out.stderr
        try:
            self.session = json.loads(text[text.index('{'):text.rindex('}') + 1])
        except ValueError:
            raise SystemExit(f'rusty dev start failed:\n{text}')
        self.runtime.origin, self.log, self.rusty = self.session['url'], self.session.get('log'), rusty

    def stop(self):
        if self.session:
            subprocess.run([self.rusty, 'dev', 'stop', self.session['id']], capture_output=True, timeout=120,
                           stdin=subprocess.DEVNULL)

    def find(self, seconds=90):
        """The window of the process that serves the origin."""
        port = int(self.runtime.origin.rsplit(':', 1)[1].strip('/'))
        until = now() + seconds
        while now() < until:
            table = processes()
            owners = set()
            for owner in listeners(port):
                owners |= family(owner, table)
            for window in windows():
                if pid_of(window) in owners and table.get(pid_of(window), ('', 0, ''))[2].startswith('rusty-product'):
                    self.window, self.pid = window, pid_of(window)
                    return
            time.sleep(0.02)
        raise SystemExit(f'no window of the game at {self.runtime.origin}')

    def lines(self):
        if not self.log:
            return []
        with open(self.log, encoding='utf-8', errors='replace') as log:
            return log.read().splitlines()


def listeners(port):
    """The processes that listen on `port`."""
    out = subprocess.run(['netstat', '-ano', '-p', 'TCP'], capture_output=True, text=True).stdout
    return {int(line.split()[-1]) for line in out.splitlines() if re.search(rf':{port}\s.*\s0\.0\.0\.0:0\s', line)}


class Watch:
    """Reads the game, the machine and the window in front all the time."""

    def __init__(self, game):
        self.game, self.going = game, True
        self.front, self.frames, self.samples, self.times, self.sound, self.failed = [], {}, [], [], [], []
        self.settings = {}
        self.threads = [threading.Thread(target=target, daemon=True) for target in
                        (self.watch_front, self.watch_frames, self.watch_machine)]
        for thread in self.threads:
            thread.start()

    def watch_front(self):
        kernel32.SetThreadPriority(HANDLE(-2), 2)
        ctypes.WinDLL('winmm').timeBeginPeriod(1)
        last = 0
        while self.going:
            window = user32.GetForegroundWindow()
            if window != last:
                self.front.append((now(), window, title_of(window) if window else ''))
                last = window
            time.sleep(0.001)

    def watch_frames(self):
        while self.going:
            asked = now()
            try:
                renderer = json_of(self.game.runtime.debug('engine.renderer'))['renderer']
                for frame in (renderer.get('window') or {}).get('shown', []):
                    self.frames[frame['atUnixMs']] = frame
                self.settings = renderer.get('settings') or {}
                clock = json_of(self.game.runtime.debug('engine.time'))
                self.times.append((now(), clock))
            except (KeyError, TypeError, ValueError) as error:
                self.failed.append((asked, repr(error)[:200]))
            time.sleep(0.4)

    def watch_machine(self):
        card, sound, last = GraphicsCounters(), SoundLevel(), 0
        while self.going:
            if now() - last >= 1:
                last = now()
                pids = family(self.game.pid, processes())
                self.samples.append((last, {**usage(self.game.pid), **card.read(pids)}))
            self.sound.append((now(), sound.read()))
            time.sleep(0.05)

    def stop(self):
        self.going = False
        for thread in self.threads:
            thread.join(10)


def json_of(answer):
    if isinstance(answer, dict) and isinstance(answer.get('message'), str):
        try:
            return json.loads(answer['message'])
        except ValueError:
            return answer
    return answer


class Switching:
    def __init__(self, args, game, route, out):
        self.args, self.game, self.input, self.out = args, game, route, out
        self.watch = Watch(game)
        self.random = random.Random(args.seed)
        self.rows, self.others, self.silent, self.instead = [], {}, 0, []

    def ask(self, expression):
        """What `expression` is in the UI page; None, and counted, when the page gives no answer."""
        answer = self.game.runtime.eval(expression)
        if 'value' not in answer:
            self.silent += 1
            print(f'  the UI page: {str(answer)[-200:]}', flush=True)
        return answer.get('value')

    # -- keys and windows
    def press(self, *names, hold=0.02):
        for name in names:
            self.input.key(name, True)
        time.sleep(hold)
        for name in reversed(names):
            self.input.key(name, False)

    def alt_tab(self):
        self.input.key('Alt_L', True)
        self.press('Tab', hold=0.005)
        self.input.key('Alt_L', False)

    def ahead(self):
        return user32.GetForegroundWindow()

    def wait_for(self, test, seconds=SWITCH_S):
        until = now() + seconds
        while now() < until:
            if test():
                return True
            time.sleep(0.002)
        return False

    def raise_window(self, window):
        """Puts a window in front without a switch, to begin a step."""
        for _ in range(20):
            if self.ahead() == window:
                return
            self.press('Alt_L')
            user32.SetForegroundWindow(window)
            if self.wait_for(lambda: self.ahead() == window, 0.3):
                return
        raise SystemExit(f'{title_of(window)!r} does not come to the front; {title_of(self.ahead())!r} stays there')

    def other(self, kind):
        """The window of `kind` to switch to, started when first asked for."""
        if kind in self.others:
            return self.others[kind][0]
        title = f'switching {kind} {os.getpid()}'
        if kind == 'gpu' and self.args.partner:
            window = next((one for one in windows() if self.args.partner in title_of(one)), None)
            if not window:
                raise SystemExit(f'no window titled {self.args.partner!r}')
            self.others[kind] = (window, None)
            return window
        if kind == 'gpu':
            self.profile = tempfile.mkdtemp(prefix='switching-')
            page = os.path.join(self.profile, 'gpu.html')
            with open(page, 'w') as file:
                file.write(GPU_PAGE % title)
            browser = next(path for path in (
                os.path.expandvars(r'%ProgramFiles(x86)%\Microsoft\Edge\Application\msedge.exe'),
                os.path.expandvars(r'%ProgramFiles%\Microsoft\Edge\Application\msedge.exe')) if os.path.exists(path))
            process = subprocess.Popen([browser, f'--app=file:///{page}', f'--user-data-dir={self.profile}',
                                        '--no-first-run', '--window-size=1500,900'])
        else:
            process = subprocess.Popen([sys.executable, os.path.abspath(__file__), '--other', kind, title],
                                       stdout=open(os.path.join(self.out, f'other-{kind}.ndjson'), 'w'))
        found = []

        def there():
            found[:] = [one for one in windows() if title in title_of(one)]
            return bool(found)
        if not self.wait_for(there, 20):
            raise SystemExit(f'the {kind} window did not open')
        self.others[kind] = (found[0], process)
        return found[0]

    def pair(self, kind, play=True):
        """The game in front and played, and the window of `kind` the next one behind it."""
        other = self.other(kind)
        self.raise_window(other)
        self.raise_window(self.game.window)
        time.sleep(0.5)
        if play and not self.args.free:
            self.play()
        return other

    def state(self):
        """`playing` with the pointer held, `menu` with the options menu open, `button` where a click in the middle would press one, else `free`."""
        page = self.ask(PAGE_STATE)
        if page is None:
            return 'no answer'
        return 'playing' if page.get('held') else 'menu' if page.get('menu') else 'button' if page.get('button') else 'free'

    def play(self):
        """Into the game as a player goes: out of the options menu or the game's own, and a click for the pointer."""
        for turn in range(4):
            state = self.state()
            if state in ('playing', 'no answer'):
                break
            if state == 'menu' or state == 'button' and turn == 0:
                self.press('Escape')
            else:
                self.middle()
                self.input.button('left', True); time.sleep(0.05); self.input.button('left', False)
            time.sleep(0.6)

    def switch(self, to):
        """One Alt+Tab, until `to` is in front. When it was, or None."""
        self.alt_tab()
        if self.wait_for(lambda: self.ahead() == to):
            return now()
        self.instead.append(title_of(self.ahead()) or 'no window')
        return None

    # -- a step
    def step(self, name, act):
        print(f'{name}:', flush=True)
        lines, began = len(self.game.lines()), now()
        before = usage(self.game.pid)
        refused = set(self.watch.settings.get('refused') or {})
        note = {}
        marks = act(note) or {}
        time.sleep(1.2)
        ended = now()
        row = {'step': name, 'seconds': round(ended - began, 1), **note, **self.read(began, ended, marks)}
        after = usage(self.game.pid)
        row['grew'] = {key: round(after.get(key, 0) - before.get(key, 0), 1)
                       for key in ('private_mb', 'handles', 'threads', 'gdi', 'user')}
        vram = [sample['vram_mb'] for at, sample in list(self.watch.samples) if at >= began - 1.5]
        row['grew']['vram_mb'] = round(vram[-1] - vram[0]) if vram else None
        row['log'] = [line[:400] for line in self.game.lines()[lines:] if BAD_LINES.search(line)][:30]
        if name != 'load':
            row['given_up'] = {setting: why for setting, why in (self.watch.settings.get('refused') or {}).items()
                               if setting not in refused}
        row['faults'] = self.faults(row)
        self.rows.append(row)
        print('  ' + json.dumps({key: value for key, value in row.items() if key != 'step'}), flush=True)
        return row

    def faults(self, row):
        found = []
        if not user32.IsWindow(self.game.window):
            found.append('the window is gone')
        elif pid_of(self.game.window) != self.game.pid:
            found.append('another process owns the window')
        elif user32.IsHungAppWindow(self.game.window):
            found.append('the window does not answer')
        if any(re.search(r'panicked|exited unexpectedly|device (is |was )?lost|lost device|aborting', line, re.I)
               for line in row['log']):
            found.append('the log has a crash or a lost device')
        if row.get('missed'):
            found.append(f"{row['missed']} switches did not happen; in front instead: {', '.join(self.instead)}")
        self.instead = []
        for setting, why in (row.get('given_up') or {}).items():
            found.append(f'the renderer gave up {setting}: {why}')
        if self.silent:
            found.append(f'the UI page gave no answer {self.silent} times')
            self.silent = 0
        if 'camera' in row and None in row['camera']:
            found.append('no camera could be read, so whether the view turned or a key stuck is unknown')
        if (row.get('turned') or 0) > MOST_TURNED:
            found.append(f"the view turned {row['turned']} degrees by the pointer over there")
        if row.get('walked') and (row.get('moves_in_play') or 0) > row['walked'] / 2:
            found.append(f"nobody holds a key and the camera still moves, {row['moves_in_play']} in a second")
        for drag in ('move', 'resize'):
            told = row.get(drag)
            if told and not any(told['went']):
                found.append(f'the {drag} did not happen')
            elif told and told.get('longest_gap_ms', DRAG_S * 1000) >= DRAG_GAP_MS:
                found.append(f"the picture stood still for {told.get('longest_gap_ms', DRAG_S * 1000)} ms during the {drag}")
        if row.get('whole_word') is False:
            found.append(f"the text field holds {row['typed']!r}, not 'overthere'")
        return found

    def span(self, began, ended):
        """Frames, steps and cost between two times."""
        frames = sorted(at / 1000 for at in list(self.watch.frames) if began * 1000 <= at <= ended * 1000)
        gaps = [(b - a) * 1000 for a, b in zip(frames, frames[1:])]
        samples = [sample for at, sample in list(self.watch.samples) if began <= at <= ended]
        times = [(at, clock) for at, clock in list(self.watch.times) if began <= at <= ended]
        sound = [level for at, level in list(self.watch.sound) if began <= at <= ended and level is not None]
        out = {'frames_per_s': round(len(frames) / max(ended - began, 0.001), 1)}
        if gaps:
            out.update(longest_gap_ms=round(max(gaps)), stops=sum(gap >= STOP_MS for gap in gaps))
        if len(samples) > 1:
            spent = [(at, sample) for at, sample in list(self.watch.samples) if began <= at <= ended]
            cores = (spent[-1][1]['cpu'] - spent[0][1]['cpu']) / (spent[-1][0] - spent[0][0])
            out.update(cpu_cores=round(cores, 2), gpu=round(statistics.fmean(s['gpu'] for s in samples), 1),
                       vram_mb=round(samples[-1]['vram_mb']), private_mb=round(samples[-1]['private_mb']))
        if len(times) > 1:
            steps = [step_of(clock) for _, clock in times]
            if None not in steps:
                out['steps_per_s'] = round((steps[-1] - steps[0]) / (times[-1][0] - times[0][0]), 1)
        if sound:
            out['sound'] = round(max(sound), 3)
        return out

    def read(self, began, ended, marks):
        out = {'whole': self.span(began, ended), **self.stages(began, ended)}
        if 'away' in marks:
            left, back = marks['away']
            out['away'] = self.span(left + 0.5, back)
            out['after'] = self.span(back, min(ended, back + AFTER_S))
            first = min((at for at in list(self.watch.frames) if at > back * 1000), default=None)
            out['first_frame_ms'] = None if first is None else round(first - back * 1000)
        return out

    def stages(self, began, ended):
        """The longest each stage of a frame took, and the slow frames with the time since the window in front last changed."""
        longest, slow = {}, []
        fronts = [at for at, _, _ in list(self.watch.front)]
        for at, frame in sorted(self.watch.frames.copy().items()):
            stages = frame.get('stagesMs') or {}
            if not began * 1000 <= at <= ended * 1000:
                continue
            for name, ms in stages.items():
                longest[name] = max(longest.get(name, 0), round(ms, 1))
            if max(stages.values(), default=0) >= SLOW_STAGE_MS:
                since = min((at / 1000 - front for front in fronts if front <= at / 1000), default=None)
                slow.append({'step': frame['step'], 'since_switch_ms': since and round(since * 1000),
                             **{name: round(ms, 1) for name, ms in stages.items() if ms >= 1}})
        slow.sort(key=lambda frame: -max(ms for name, ms in frame.items() if name not in ('step', 'since_switch_ms')))
        return {'longest_stage_ms': longest, 'slow_frames': len(slow), 'slowest': slow[:10]}

    def ears(self):
        self.ask(PAGE_EARS)

    def heard(self, since):
        return [event for event in self.ask('window.__switching || []') or [] if event['at'] >= since * 1000]

    # -- the steps
    def front(self, note):
        self.pair('cover')
        note['began'] = self.state()
        began = now()
        time.sleep(self.args.away)
        note['kept_front'] = self.ahead() == self.game.window
        return {'away': (began, now())}

    def away(self, kind):
        def act(note):
            other = self.pair(kind)
            self.ears()
            note['began'] = self.state()
            left = self.switch(other)
            note['missed'] = int(left is None)
            if left is None:
                return None
            picture(os.path.join(self.out, f'{kind}-away.png'))
            time.sleep(self.args.away)
            asked = now()
            back = self.switch(self.game.window)
            note['missed'] += int(back is None)
            if back is None:
                self.raise_window(self.game.window)
                return None
            note['switch_ms'] = round((back - asked) * 1000)
            time.sleep(AFTER_S)
            note['came_back'] = self.state()
            note['picture'] = picture(os.path.join(self.out, f'{kind}-back.png'))
            note['heard'] = tally(self.heard(left - 1))
            return {'away': (left, back)}
        return act

    def rapid(self, note):
        other = self.pair('cover')
        self.ears()
        began, busy = now(), 0
        for number in range(self.args.switches):
            self.alt_tab()
            time.sleep(self.random.choice(RAPID_MS) / 1000)
            if self.args.busy and number % 10 == 0:
                self.game.runtime.debug(self.args.busy[busy % len(self.args.busy)])
                busy += 1
        time.sleep(0.5)
        # Which of the two is in front now depends on how many Windows took.
        fronts = [window for at, window, _ in list(self.watch.front) if at >= began]
        note['sent'] = self.args.switches
        note['to_game'], note['to_other'] = fronts.count(self.game.window), fronts.count(other)
        self.raise_window(self.game.window)
        ended = now()
        time.sleep(AFTER_S)
        note['picture'] = picture(os.path.join(self.out, 'rapid-back.png'))
        note['heard'] = tally(self.heard(began))
        return {'away': (began, ended)}

    def keys(self, note):
        """Out and back by the Windows key, Win+D and the window's minimize command."""
        self.pair('beside')
        self.ears()
        game, ways, began = self.game.window, {}, now()
        for name, times, out, back in (
                ('start', 5, lambda: self.press('Super_L'), lambda: self.press('Super_L')),
                ('desktop', 5, lambda: self.press('Super_L', 'd'), lambda: self.press('Super_L', 'd')),
                ('minimize', 10, lambda: user32.PostMessageW(game, 0x112, 0xF020, 0), self.alt_tab)):
            done = 0
            for _ in range(times):
                out()
                left = self.wait_for(lambda: self.ahead() != game)
                time.sleep(0.7)
                back()
                # Win+D brings the windows back and may put another in front.
                came = self.wait_for(lambda: not user32.IsIconic(game) and (name == 'desktop' or self.ahead() == game))
                done += left and came
                if not came and user32.IsIconic(game):
                    user32.ShowWindow(HANDLE(game), 9)
                time.sleep(0.3)
                self.raise_window(game)
                time.sleep(0.4)
            ways[name] = f'{done} of {times}'
        note['ways'] = ways
        note['picture'] = picture(os.path.join(self.out, 'keys-back.png'))
        note['heard'] = tally(self.heard(began))

    def minimized(self, note):
        self.pair('beside')
        game = self.game.window
        user32.PostMessageW(game, 0x112, 0xF020, 0)
        note['missed'] = int(not self.wait_for(lambda: user32.IsIconic(game) and self.ahead() != game))
        left = now()
        time.sleep(self.args.away)
        back = self.switch(game)
        if back is None:
            note['missed'] += 1
            user32.ShowWindow(HANDLE(game), 9)
            self.raise_window(game)
            back = now()
        time.sleep(AFTER_S)
        note['picture'] = picture(os.path.join(self.out, 'minimized-back.png'))
        return {'away': (left, back)}

    def taskbar(self, note):
        """Minimized and brought back by clicks on the game's button in the taskbar."""
        self.pair('beside')
        note['began'] = self.state()
        if note['began'] == 'playing':
            # A player frees the pointer first: the game holds it.
            self.press('Escape')
            time.sleep(0.6)
        game, program = self.game.window, program_of(self.game.pid)
        asked = subprocess.run(['powershell', '-NoProfile', '-Command', TASKBAR_BUTTONS], capture_output=True, text=True)
        buttons = [button for button in json.loads(asked.stdout or '[]') if button['app'].lower().endswith('\\' + program.lower())]
        note['button'] = [button['name'] for button in buttons]
        if len(buttons) != 1:
            note['missed'] = 2 * TASKBAR_TIMES
            self.instead.append(f'{len(buttons)} taskbar buttons of {program} {asked.stderr[-300:]}')
            return
        point = w.POINT(round(buttons[0]['x']), round(buttons[0]['y']))
        if pid_of(user32.WindowFromPoint(point)) == self.game.pid:
            note['not_run'] = 'the game covers the taskbar'
            return
        self.ears()
        began, backs, minimized = now(), [], 0
        for _ in range(TASKBAR_TIMES):
            self.click_at(point)
            minimized += bool(self.wait_for(lambda: user32.IsIconic(game) and self.ahead() != game))
            time.sleep(0.7)
            self.click_at(point)
            if self.wait_for(lambda: not user32.IsIconic(game) and self.ahead() == game):
                backs.append(now())
            time.sleep(0.7)
        note['ways'] = {'taskbar out': f'{minimized} of {TASKBAR_TIMES}', 'back': f'{len(backs)} of {TASKBAR_TIMES}'}
        note['missed'] = 2 * TASKBAR_TIMES - minimized - len(backs)
        frames = sorted(self.watch.frames.copy())
        firsts = [next((at - back * 1000 for at in frames if at > back * 1000), None) for back in backs]
        note['first_frames_ms'] = [None if first is None else round(first) for first in firsts]
        note['picture'] = picture(os.path.join(self.out, 'taskbar-back.png'))
        note['heard'] = tally(self.heard(began))
        note['came_back'] = self.state()
        if not self.args.free:
            self.play()
            note['plays_again'] = self.state()

    def drag(self, note):
        """The window moved by its title bar and resized by its lower right corner."""
        self.pair('beside', play=False)
        rect = self.rect()
        monitor = user32.GetSystemMetrics(0), user32.GetSystemMetrics(1)
        if rect.right - rect.left >= monitor[0] or rect.bottom - rect.top >= monitor[1]:
            note['not_run'] = 'the window is not a windowed one'
            return
        for name, x, y in (('move', (rect.left + rect.right) // 2, rect.top + 12), ('resize', rect.right - 3, rect.bottom - 3)):
            before = self.rect()
            user32.SetCursorPos(x, y)
            self.input.mouse(0x0001)
            time.sleep(0.3)
            self.input.button('left', True)
            began = now()
            while now() - began < DRAG_S:
                # There and back, so the window ends as it began.
                far = round(120 * math.sin(math.pi * min((now() - began) / DRAG_S, 1)))
                user32.SetCursorPos(x - far, y - far)
                self.input.mouse(0x0001)
                if name not in note and now() - began > DRAG_S / 2:
                    middle = self.rect()
                    note[name] = {'went': [middle.right - before.right, middle.bottom - before.bottom]}
                time.sleep(0.02)
            ended = now()
            self.input.button('left', False)
            time.sleep(1.5)
            note[name].update(self.span(began, ended))
        note['picture'] = picture(os.path.join(self.out, 'drag-after.png'))

    def rect(self):
        rect = w.RECT()
        user32.GetWindowRect(self.game.window, ctypes.byref(rect))
        return rect

    def click_at(self, point):
        user32.SetCursorPos(point.x, point.y)
        self.input.mouse(0x0001)
        time.sleep(0.1)
        self.input.button('left', True); time.sleep(0.05); self.input.button('left', False)

    def middle(self):
        rect = self.rect()
        user32.SetCursorPos((rect.left + rect.right) // 2, (rect.top + rect.bottom) // 2)
        self.input.mouse(0x0001)

    def held(self, note):
        """Away with W and the left button down, let go of while away."""
        other = self.pair('beside')
        self.play()
        note['began'] = self.state()
        self.ears()
        began = now()
        note['pointer'] = [pointer()]
        note['camera'] = [self.camera()]
        self.input.key('w', True)
        self.input.button('left', True)
        time.sleep(0.6)
        left = self.switch(other)
        note['missed'] = int(left is None)
        note['pointer'].append(pointer())
        note['camera'].append(self.camera())
        self.input.button('left', False)
        self.input.key('w', False)
        time.sleep(1.0)
        note['camera'].append(self.camera())
        # The view must not turn by what the pointer did over there.
        for _ in range(20):
            self.input.rel(15, 5)
            time.sleep(0.01)
        back = self.switch(self.game.window)
        note['missed'] += int(back is None)
        time.sleep(0.3)
        note['camera'].append(self.camera())
        note['pointer'].append(pointer())
        time.sleep(1.5)
        note['camera'].append(self.camera())
        note['walked'] = moved(note['camera'][0], note['camera'][1])
        note['turned'] = turned(note['camera'][2], note['camera'][3])
        note['moves_after'] = moved(note['camera'][3], note['camera'][4])
        note['heard'] = tally(self.heard(began))
        note['came_back'] = self.state()
        self.play()
        note['plays_again'] = self.state()
        note['pointer'].append(pointer())
        time.sleep(0.5)
        again = self.camera()
        time.sleep(1.0)
        note['moves_in_play'] = moved(again, self.camera())
        return {'away': (left or began, back or now())}

    def camera(self):
        """Where the game's first camera stands and the way it looks; None where no camera is published."""
        answer = json_of(self.game.runtime.debug('engine.scene.composition'))
        cameras = answer.get('cameras') if isinstance(answer, dict) else None
        if not cameras:
            return None
        pose, basis = cameras[0]['pose'], cameras[0].get('basis')
        yaw, pitch = math.radians(pose['yawDegrees']), math.radians(pose['pitchDegrees'])
        return {'at': pose['position'], 'looks': basis['forward'] if basis else [
            math.sin(yaw) * math.cos(pitch), math.sin(pitch), -math.cos(yaw) * math.cos(pitch)]}

    def text(self, note):
        """A word typed into a field of the page, half before a switch and half after it."""
        other = self.pair('beside', play=False)
        self.ask('(() => { const i = document.createElement("input"); i.id = "__switchingText";'
                               'i.style = "position:fixed;left:20px;top:20px;z-index:2147483647";'
                               'document.body.append(i); i.focus(); return 1; })()')
        time.sleep(0.5)
        for letter in 'over':
            self.press(letter); time.sleep(0.05)
        left = self.switch(other)
        for letter in 'xx':
            self.press(letter); time.sleep(0.05)
        back = self.switch(self.game.window)
        note['missed'] = int(left is None) + int(back is None)
        time.sleep(0.3)
        for letter in 'there':
            self.press(letter); time.sleep(0.05)
        time.sleep(0.4)
        note['typed'] = self.ask('(() => { const i = document.getElementById("__switchingText");'
                         'const v = i.value; i.remove(); return v; })()')
        note['whole_word'] = note['typed'] == 'overthere'

    def load(self, note):
        """Back and forth while the game opens and loads."""
        other = self.other('cover')
        began = now()
        self.raise_window(self.game.window)
        for _ in range(self.args.switches // 2):
            self.alt_tab()
            time.sleep(self.random.choice(RAPID_MS) / 1000 + 0.05)
        fronts = [window for at, window, _ in list(self.watch.front) if at >= began]
        note['sent'] = self.args.switches // 2
        note['to_game'], note['to_other'] = fronts.count(self.game.window), fronts.count(other)
        self.raise_window(self.game.window)
        return {'away': (began, now())}

    def close(self):
        self.watch.stop()
        for _, process in self.others.values():
            if process:
                process.terminate()


def step_of(clock):
    for key in ('stepCount', 'step', 'steps', 'simulationStep'):
        for level in (clock, *(value for value in clock.values() if isinstance(value, dict))):
            if isinstance(level.get(key), (int, float)):
                return level[key]
            if isinstance(level.get(key), str) and level[key].isdigit():
                return int(level[key])
    return None


def tally(events):
    """What the page heard, by kind and key, and the keys that went down and never came up."""
    counts, down = collections.Counter(), set()
    for event in events:
        name = event.get('code') or (str(event['held']) if 'held' in event else '')
        counts[f"{event['kind']} {name}".strip()] += 1
        if event['kind'] == 'keydown':
            down.add(name)
        elif event['kind'] == 'keyup':
            down.discard(name)
        elif event['kind'] == 'blur':
            down.clear()
    return {'counts': dict(counts), 'still_down': sorted(down)}


def moved(a, b):
    """How far the camera went between two readings."""
    return round(math.dist(a['at'], b['at']), 3) if a and b else None


def turned(a, b):
    """The degrees the view turned between two readings."""
    if not a or not b:
        return None
    return round(math.degrees(2 * math.asin(min(1.0, math.dist(a['looks'], b['looks']) / 2))), 2)


def report(args, switching, game):
    head = ['step', 'seconds', 'switches', 'frames/s', 'longest gap ms', 'steps/s', 'cores', 'GPU %', 'sound',
            'after: first frame, longest gap ms', 'longest stage ms', 'grew MB/graphics MB/handles/threads', 'faults']
    lines = [f"# Switching windows: {args.name or game.runtime.origin}", '', f"Window UI: {switching.ui}", '',
             '| ' + ' | '.join(head) + ' |', '|' + '---|' * len(head)]
    for row in switching.rows:
        away = row.get('away') or row['whole']
        after = row.get('after', {})
        if 'sent' in row:
            switches = f"{row['sent']} sent, {row['to_game']}+{row['to_other']} came"
        else:
            switches = row.get('not_run') or ', '.join(f"{name} {row[name]['frames_per_s']} frames/s" for name in ('move', 'resize') if name in row) or ', '.join(f'{way} {done}' for way, done in row.get('ways', {}).items()) or \
                ('' if row['step'] == 'front' else '1')
        grew = row['grew']
        lines.append('| ' + ' | '.join(str(cell) for cell in (
            row['step'], row['seconds'], switches, away['frames_per_s'], away.get('longest_gap_ms', ''),
            away.get('steps_per_s', ''), away.get('cpu_cores', ''), away.get('gpu', ''), away.get('sound', ''),
            f"{row.get('first_frame_ms', '')}, {after.get('longest_gap_ms', '')}",
            '{} {}'.format(*max(row['longest_stage_ms'].items(), key=lambda stage: stage[1], default=('', ''))),
            f"{grew['private_mb']}/{grew['vram_mb']}/{grew['handles']}/{grew['threads']}", '; '.join(row['faults']))) + ' |')
    return '\n'.join(lines) + '\n'


def main():
    if len(sys.argv) == 4 and sys.argv[1] == '--other':
        return other_window(sys.argv[2], sys.argv[3])
    parser = argparse.ArgumentParser()
    parser.add_argument('--out', required=True)
    parser.add_argument('--project')
    parser.add_argument('--runtime')
    parser.add_argument('--window-ui', default='servo', choices=['servo', 'chromium'])
    parser.add_argument('--origin')
    parser.add_argument('--title')
    parser.add_argument('--log')
    parser.add_argument('--name')
    parser.add_argument('--label', default='switching')
    parser.add_argument('--mode', choices=['fullscreen', 'maximized', 'windowed'])
    parser.add_argument('--say', action='append', default=[])
    parser.add_argument('--busy', action='append', default=[])
    parser.add_argument('--settle', type=float, default=5)
    parser.add_argument('--away', type=float, default=20)
    parser.add_argument('--switches', type=int, default=100)
    parser.add_argument('--seed', type=int, default=12924)
    parser.add_argument('--partner')
    parser.add_argument('--free', action='store_true')
    parser.add_argument('--only', default=','.join(STEPS))
    args = parser.parse_args()
    if sys.platform != 'win32':
        parser.error('the switching runs on a Windows desktop')
    if bool(args.project) == bool(args.origin):
        parser.error('give --project <dir> or --origin <url> of a running window product')
    os.makedirs(args.out)
    game, switching = Game(args), None
    game.start()
    try:
        game.find()
        route = green_path.WindowsInput(title_of(game.window))
        switching = Switching(args, game, route, args.out)
        wanted = args.only.split(',')
        if 'load' in wanted and args.project:
            switching.step('load', switching.load)
        switching.wait_for(lambda: len(switching.watch.frames) > 10, 60)
        switching.ui = game.runtime.window().get('ui')
        if args.mode:
            game.runtime.debug('engine.options.change '
                               + json.dumps({'choose': {'id': 'windowMode', 'value': args.mode}}))
        time.sleep(args.settle)
        for command in args.say:
            print('  said', command, json.dumps(game.runtime.debug(command))[:300], flush=True)
        time.sleep(args.settle)
        acts = {'front': switching.front, 'rapid': switching.rapid, 'keys': switching.keys,
                'minimized': switching.minimized, 'taskbar': switching.taskbar, 'drag': switching.drag, 'held': switching.held, 'text': switching.text,
                **{kind: switching.away(kind) for kind in ('cover', 'beside', 'gpu')}}
        for name in wanted:
            if name in acts:
                switching.step(name, acts[name])
                if switching.rows[-1]['faults'] and not user32.IsWindow(game.window):
                    break
    finally:
        if switching:
            switching.close()
        game.stop()
        with open(os.path.join(args.out, 'game.log'), 'w', encoding='utf-8') as file:
            file.write('\n'.join(game.lines()) + '\n')
        if switching:
            with open(os.path.join(args.out, 'frames.json'), 'w') as file:
                json.dump({'frames': list(switching.watch.frames.values()), 'samples': switching.watch.samples,
                           'times': switching.watch.times, 'sound': switching.watch.sound,
                           'failed': switching.watch.failed,
                           'front': [(at, title) for at, _, title in switching.watch.front]}, file)
            with open(os.path.join(args.out, 'results.json'), 'w') as file:
                json.dump(switching.rows, file, indent=1)
    table = report(args, switching, game)
    with open(os.path.join(args.out, 'results.md'), 'w') as file:
        file.write(table)
    print(table)
    sys.exit(1 if any(row['faults'] for row in switching.rows) else 0)


if __name__ == '__main__':
    main()
