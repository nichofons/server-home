# Server Home

Start and stop my localhost servers from one window. Windows only. See [PLAN.md](PLAN.md) for the design.

## Install

Run `npm install` once after cloning. Then run `npm run tauri build` and the installer in `src-tauri/target/release/bundle/nsis`. The server list is
`%APPDATA%\com.nichofons.serverhome\servers.json`; Edit config opens it.

## Default servers

`src-tauri/src/default-servers.json` is built into the app and becomes the server list on first run. It isn't in
git; without it the build uses `default-servers.example.json`. Copy that to make your own.

## Development

Run `npm install` first if you haven't. Close the installed app too: only one copy can run, including the development one.

| Task | Command |
|---|---|
| Run the app | `npm run tauri dev` |
| Rust tests | `cargo test --lib` in `src-tauri` |
| Try one real server | `$env:ENTRY='example-site'; cargo test --lib real_entry -- --ignored --nocapture` in `src-tauri` |
| Run with a separate config | `$env:SERVER_HOME_CONFIG='C:\path\servers.json'; npm run tauri dev` |
| Rebuild the icons | `npx tauri icon app-icon.svg` |
| Type-check the window | `npm run check` |
