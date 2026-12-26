# Driving the real window

`run.mjs` starts the app in its real window with a small made-up Steam folder,
and uses it as a person would: it picks maps, generates, cancels, opens native
dialogs, closes the window. It builds what it needs first; `--no-build` uses
what was built last, `--keep-going` does not stop at the first step that fails.
There are no packages to install here, but the interface needs its own:
`npm --prefix ui ci`.

With `scripts/fetch-reference.sh` run before, it also uses the real map
`dm_lockdown`. Pictures of the window and a log go to `e2e/out`.

## Linux

It needs WebKit's WebDriver (`webkit2gtk-driver`), `xvfb`, ImageMagick, Python 3
with `libX11` and `libXtst`, and `cargo install tauri-driver`. From the root of
the repository:

    xvfb-run -a -s "-screen 0 1280x800x24" node e2e/run.mjs

## Windows

It needs `msedgedriver.exe` of the same version as the WebView2 runtime. CI runs it on every push (`.github/workflows/build.yml`).

    $env:E2E_NATIVE_DRIVER = 'C:\path\to\msedgedriver.exe'
    node e2e/run.mjs

The release build is used. The settings go to their real folder and are removed
afterwards, so it refuses to run where EasyMesh has been used before.

Run it as an ordinary user. As administrator, WebView2 takes the port for the
driver only from the registry; the workflow shows how to put it there.

## Variables

- `E2E_APP`: another built app to use.
- `E2E_NATIVE_DRIVER`: `msedgedriver.exe`, if it is not on `PATH`. Windows only.
- `E2E_PORT`: the port of the driver (4444). The next one is used too.
