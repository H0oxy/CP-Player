# Luma interface languages

Choose **Settings → Language** in the OBS dock. The saved setting in `player.json` is `language`, with three supported values.

| Value | Display |
| --- | --- |
| `auto` | Russian for a Russian Windows display language, English for other display languages |
| `ru` | Russian |
| `en` | English |

The player checks the Windows user interface language at startup. An unavailable Windows language or a non-Windows host falls back to Russian. Unsupported values in a saved file use automatic selection. Invalid API writes are rejected. A language change takes effect after a successful settings write.

## Live updates

- The settings endpoint and dock state contain both the preference and the resolved `lang`. Widget state only needs `lang`. This keeps all OBS browser sources independent of browser locale.
- The tray refreshes its menu on opening. **User guide** opens the local guide in the player language. When opened directly from disk, the guide follows the browser language and has its own switch.
- Use `PanelI18n.text` for dock labels. Keep titles, names, raw settings and other user values outside translation keys. In Rust, use `i18n::text` for static messages and `crate::tr!` for formatted messages.
- Switching languages keeps current playback, pending edits and active notification deadlines. Stored history text and existing playlist names are preserved. A new English configuration starts with the donation command `!song`. Switching languages leaves the configured command unchanged.

## Upgrade compatibility

The displayed product names are Luma and Luma Bridge. The executable, installation paths, installer ID, credential keys, local identity endpoint, device IDs, OBS source IDs and shared memory name retain their previous identifiers. Existing OBS sources keep their names and transforms. The plug-in checks the selected language, the other supported language and the earlier product names when looking up a source. The same browser source and dock URLs continue to work.
