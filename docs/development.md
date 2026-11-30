# Development notes

## How it is organized

```
src/state.rs        the one shared state: workspaces, terminals, settings, windows, updates
src/session.rs      starting a shell and the terminal view that shows it
src/activity.rs     what a terminal is doing now (folder, foreground program), for its automatic title
src/layout.rs       how a workspace arranges its terminals, as a tree of splits
src/model.rs        the data, in the same JSON layout as the Electron app's sdterm.json
src/store.rs        reading and writing the data file (atomic saves, import from Electron)
src/ui/             the views: sidebar, panes, settings, charts, menus, form controls
src/ui/tools/       the panes that are not terminals: files, notes, git, web
src/ui/office.rs    the office view: paints the 3D scene, turns it, dresses the people
src/office/         the 3D itself, no window, all tested: geom (solids), scene (room, areas, desks,
                    people, in chunks), mod (camera, plan, drawing, picking)
src/markdown.rs     the Markdown reader (the notes' storage format)
src/richtext.rs     the document of the notes pane: blocks, runs, editing, to and from Markdown
src/gitinfo.rs      runs git and parses what it prints (status, log, diff)
src/filetree.rs     the folder tree of the files pane
src/ssh.rs          which computer a terminal's ssh is on, and listing its folders with `ssh` itself
src/monitors.rs     the pop-out windows
src/resources.rs    the sampler behind the monitors
src/updater.rs      self-update
src/text_input.rs   a text field that works with dictation and accents
crates/gpui-terminal  the terminal view: emulation by alacritty_terminal, painting, input, mouse
```

The main idea: **shells belong to the app, not to a window.** Every terminal's shell lives in
`AppState`, so switching workspace hides a terminal without touching its shell, and a workspace can
move to another window with its processes.

Views never change data themselves. They read a snapshot of the state and call methods on it, so every
change goes through the same checks and the same saving.

## Panes

A pane is a terminal or one of the tools (`model::PaneKind`). Only terminals have a shell in
`AppState::sessions`; a tool's view belongs to the window that shows it (`ui::Root::tools`) and reads
what it points at (`Pane::target`, `Pane::body`) from the shared state, so closing one and bringing it
back from Recent loses nothing. Files that do not know `kind` read every pane as a terminal.

The web pane is the system's web view (`wry`): a native view placed over the area the pane reserves,
above the window's own drawing. The window hides it while a menu is open or the workspace is not on
screen (`Root::place_pages`). It exists on macOS and Windows only; on Linux GPUI has no host for one and
the pane opens the page in the browser. Copy and paste inside a page need the page's own context menu
until the app has an Edit menu.

## ssh and the files of the other computer

`activity::observe` reads the command line of the foreground process; when it is `ssh`, `ssh::parse_command`
says which computer (and the options needed to reach it again). After two looks in a row
`AppState::sync_ssh_links` opens a files pane beside the terminal (`Pane::body` holds the target as
JSON, `Pane::target` the folder on the other computer) and closes it when the connection ends. The
view asks for folders in the background with the user's own `ssh` (`BatchMode`, a shared connection kept
for two minutes), so nothing here can hang the window or ask for a password. Files go over that same
connection: `cat` for one file, `tar` at both ends for a folder (unpacked aside and renamed, so a failed
copy leaves nothing), and uploads refuse to overwrite (`set -C`, or a new folder). A file that is
opened is a read-only copy under the system temp folder (`sdterm-ssh/<hash>/<name>`); changes made in
it are not sent back. Remote commands run under `sh -c` so the other computer's login shell does not
matter. To try it for real, run a throwaway `sshd` on a high port as yourself (own host key,
`UsePAM no`, `AuthorizedKeysFile` in a scratch folder) and
`cargo test it_lists_the_files_of_a_real_computer -- --ignored` with `SDTERM_SSH_TEST` and
`SDTERM_SSH_DIR` set (see the test): it covers listing, open, text, folders both ways and uploads.

## The notes editor

`ui/tools/notes.rs` is a small word processor on `richtext::Doc`. Text is laid out by GPUI (`StyledText`), and
the caret, the selection and clicks are found from the text layout of each block. Typing arrives
through the same input protocol as the text field, so dictation and accents work. Keys that mean
something to the whole app (Cmd+B hides the sidebar) are bound again for the `NotesEditor` context.

## The office

`office` is plain geometry: solids cut into flat faces, a perspective camera, shaded faces sorted far to
near, and the plan of the room. The scene is built in chunks (the room, each plant, each station): the
view builds and tessellates a chunk that does not move once and paints it again from what it kept, so
only someone typing costs anything per frame. The room is always bigger than the window, with floor to
the horizon under it, so the outside is never seen. The view paints what `office::draw` returns. To look at the scene without a window,
run `SDTERM_OFFICE_PNG=/some/folder cargo test the_office_can_be_seen` and open the pictures. Who sits
where comes from `activity::observe` (the program in front of each terminal, `agent_of`) and from how
long ago the terminal last wrote (`TerminalView::quiet_for`).

## Testing

`cargo test` covers the logic: the data model against a real Electron file, layouts, the store,
resource numbers, the update feed and download, the text field's cursor moves. The views are not under
test: GPUI has no way to see a window from the command line, so they are checked by hand.

`SDTERM_DATA_DIR=/some/folder` makes the app read and write its data there instead of the real one,
to try things without touching your workspaces.

On macOS, run the app from a bundle (`scripts/bundle-dev.sh`, then `open -n "target/debug/bundle/sdterm native.app"`).
A bare program has no bundle identifier, and then macOS dictation never starts recording. The debug
build prints a trace of the text input protocol (`[ime]` lines) to stderr.

## Releasing

1. Bump `version` in `Cargo.toml` (three numbers, like `0.2.0`: the Windows installer needs that).
2. On a Mac with the Developer ID certificate and the notary profile: `scripts/package-mac.sh all`
   builds, signs and notarizes the apps and the DMGs and writes `latest-mac.json` into `dist/<version>/`.
3. The "Build" workflow builds the Linux and Windows downloads (run it by hand: Actions, Build, or
   `gh workflow run build.yml --repo sem-devs/sdterm-native`; a pushed tag like `v0.2.0` runs it too).
   Fetch them next to the Mac files: `gh run download <run id> --repo sem-devs/sdterm-native -D dist/<version>`.
4. and 5. Put the installers on the website and publish the update feeds: `scripts/publish-release.sh <version>`
   does both (it reads the store's token from `BLOB_READ_WRITE_TOKEN` or the website's `.env`, checks the
   files online against the ones in `dist/<version>`, and only then publishes the feeds). By hand, that is
   `cd scripts && npm install`, then `BLOB_READ_WRITE_TOKEN=... node scripts/publish-update.mjs dist/<version>`
   for the feeds (it checks every feed against the files it names, uploads the files and then the three
   feeds) and `scripts/upload-sdterm-downloads.mjs` in the website repo for the installers.
6. Create the GitHub release with the same files, and set `SDTERM_VERSION` in the website's
   `lib/sdterm-downloads.ts`.

What the workflow produces (in `dist/`, as two artifacts):

| File                                           | What it is                                                  |
| ---------------------------------------------- | ----------------------------------------------------------- |
| `sdterm-native-<v>-win-x64-setup.exe`          | NSIS installer, per user, `/S` silent, `/UPDATE` for updates |
| `sdterm-native-<v>-win-x64.zip`                | the plain program, no installer, does not self-update       |
| `sdterm-native-<v>-linux-x86_64.AppImage`      | one file, self-updating                                     |
| `sdterm-native-<v>-linux-amd64.deb`            | Debian and Ubuntu package                                   |
| `sdterm-native-<v>-linux-x86_64.tar.gz`        | the program with its `resources` folder                     |
| `latest-win.json`, `latest-linux.json`         | the update feeds (SHA-512 in base64)                        |
| `SHA256SUMS-win.txt`, `SHA256SUMS-linux.txt`   | checksums                                                   |

Nothing for Windows is code signed: we have no certificate, so SmartScreen warns on the first run.

The updater reads `latest-mac.json`, `latest-win.json` or `latest-linux.json` (the one for its system) from
`https://55xxovadfasfy2ql.public.blob.vercel-storage.com/sdterm/native-updates` (override with
`SDTERM_UPDATE_URL`). Each is `{ "version", "notes", "releaseDate", "files": [ { "arch": "x64", "url":
"<file name>", "sha512": "<base64>", "size": <bytes> } ] }`, written by `scripts/make-feed.mjs` (or
`scripts/package-mac.sh`). What happens next depends on the install:

- macOS: it downloads the zip, checks its SHA-512 and the app's signature, swaps the app and reopens it.
- Windows, installed with the setup: it downloads the setup, checks its SHA-512, runs it with
  `/S /UPDATE` and quits. The setup waits for the old program to be free, installs over it and starts
  the new version. A copy run from the plain zip opens the download page instead.
- Linux AppImage (the `APPIMAGE` variable is set): it downloads the AppImage, checks its SHA-512,
  replaces the file in one rename and starts the new one after quitting. A `.deb` or `.tar.gz` install
  opens the download page.

In code: `updater::can_install()` says whether the update can be installed in place and
`updater::install(file)` does it for the running system.
