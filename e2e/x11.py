"""What a person does to a window that WebDriver cannot: closing it, and using a
native dialog. Reads one command per line and answers each with a line:

    close TITLE         as the close button does
    wait TITLE          until there is such a window
    type TITLE TEXT     types the text in it, then Enter
"""

import ctypes as c
import sys
import time

x = c.CDLL("libX11.so.6")
xtst = c.CDLL("libXtst.so.6")
Window = c.c_ulong


class ClientMessage(c.Structure):
    _fields_ = [
        ("type", c.c_int), ("serial", c.c_ulong), ("send_event", c.c_int),
        ("display", c.c_void_p), ("window", Window), ("message_type", c.c_ulong),
        ("format", c.c_int), ("data", c.c_long * 5), ("padding", c.c_long * 24),
    ]


x.XOpenDisplay.restype = c.c_void_p
x.XOpenDisplay.argtypes = [c.c_char_p]
x.XDefaultRootWindow.restype = Window
x.XDefaultRootWindow.argtypes = [c.c_void_p]
x.XInternAtom.restype = c.c_ulong
x.XInternAtom.argtypes = [c.c_void_p, c.c_char_p, c.c_int]
x.XQueryTree.argtypes = [c.c_void_p, Window, c.POINTER(Window), c.POINTER(Window),
                         c.POINTER(c.POINTER(Window)), c.POINTER(c.c_uint)]
x.XFetchName.argtypes = [c.c_void_p, Window, c.POINTER(c.c_char_p)]
x.XSendEvent.argtypes = [c.c_void_p, Window, c.c_int, c.c_long, c.c_void_p]
x.XSetInputFocus.argtypes = [c.c_void_p, Window, c.c_int, c.c_ulong]
x.XKeysymToKeycode.restype = c.c_ubyte
x.XKeysymToKeycode.argtypes = [c.c_void_p, c.c_ulong]
x.XkbKeycodeToKeysym.restype = c.c_ulong
x.XkbKeycodeToKeysym.argtypes = [c.c_void_p, c.c_ubyte, c.c_uint, c.c_uint]
x.XSync.argtypes = [c.c_void_p, c.c_int]
x.XGetWindowAttributes.argtypes = [c.c_void_p, Window, c.c_void_p]
xtst.XTestFakeKeyEvent.argtypes = [c.c_void_p, c.c_uint, c.c_int, c.c_ulong]

display = x.XOpenDisplay(None)
root = x.XDefaultRootWindow(display)
SHIFT, RETURN = 0xFFE1, 0xFF0D

# A window may go away between being listed and being asked for its name.
HANDLER = c.CFUNCTYPE(c.c_int, c.c_void_p, c.c_void_p)
ignore = HANDLER(lambda *_: 0)
x.XSetErrorHandler(ignore)


def find(title):
    parent, top, children, count = Window(), Window(), c.POINTER(Window)(), c.c_uint()
    x.XQueryTree(display, root, c.byref(top), c.byref(parent), c.byref(children), c.byref(count))
    for i in range(count.value):
        name = c.c_char_p()
        if x.XFetchName(display, children[i], c.byref(name)) and name.value.decode() == title:
            return children[i]
    return None


def wait(title):
    for _ in range(200):
        window = find(title)
        if window:
            return window
        time.sleep(0.05)
    raise RuntimeError(f"there is no window called {title}")


def close(title):
    event = ClientMessage(type=33, window=wait(title), format=32)
    event.message_type = x.XInternAtom(display, b"WM_PROTOCOLS", 0)
    event.data[0] = x.XInternAtom(display, b"WM_DELETE_WINDOW", 0)
    x.XSendEvent(display, event.window, 0, 0, c.byref(event))


def press(keysym):
    code = x.XKeysymToKeycode(display, keysym)
    shift = x.XKeysymToKeycode(display, SHIFT)
    shifted = x.XkbKeycodeToKeysym(display, code, 0, 0) != keysym
    if shifted:
        xtst.XTestFakeKeyEvent(display, shift, 1, 0)
    xtst.XTestFakeKeyEvent(display, code, 1, 0)
    xtst.XTestFakeKeyEvent(display, code, 0, 0)
    if shifted:
        xtst.XTestFakeKeyEvent(display, shift, 0, 0)
    x.XSync(display, 0)
    time.sleep(0.02)


def type_in(title, text):
    window = wait(title)
    time.sleep(0.5)
    # There is no window manager to give it the focus.
    x.XSetInputFocus(display, window, 2, 0)
    x.XSync(display, 0)
    time.sleep(0.2)
    for char in text:
        press(ord(char))
        if char == "/":
            # The dialog reads the folder and completes what is typed. If it does so
            # between two letters, the result is neither.
            time.sleep(0.3)
    time.sleep(0.5)
    press(RETURN)


for line in sys.stdin:
    command, _, rest = line.rstrip("\n").partition("\t")
    try:
        title, _, text = rest.partition("\t")
        {"close": lambda: close(title), "wait": lambda: wait(title), "type": lambda: type_in(title, text)}[command]()
        x.XSync(display, 0)
        print("ok", flush=True)
    except Exception as error:
        print(f"error: {error}", flush=True)
