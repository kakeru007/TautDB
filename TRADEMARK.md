# Trademark Policy

The TautDB **source code** is licensed under the [Apache License 2.0](LICENSE). That license covers the code only. Section 6 of the license states that it grants no permission to use the project's trade names, trademarks, or logos.

This policy explains how the **TautDB name and logo** may be used. Its purpose is to make sure users can tell an official TautDB build apart from a modified one, because TautDB reads and writes production databases and people need to know who built the binary they run.

## What the marks are

- The name **TautDB**.
- The TautDB logos in [`.github/tautdb-logo.svg`](.github/tautdb-logo.svg), [`.github/tautdb-logo-dark.svg`](.github/tautdb-logo-dark.svg), and the application icons in `tautdb/src-tauri/icons/`.

## Allowed without asking

- Referring to the project by name: "works with TautDB", "a guide to migrating MariaDB with TautDB", "I contributed to TautDB".
- Using the name and logo in articles, talks, tutorials, videos, and reviews about TautDB, as long as it is clear you are not the project.
- Redistributing an **unmodified** official release, under its original name.
- Building from source for your own use or your organization's internal use, modified or not.
- Linking to this repository or the official releases with the logo.

## Not allowed without written permission

- Distributing a **modified** build (a fork, a patched binary, a repackage with extra software) under the name **TautDB** or with the TautDB logo or icons.
- Using **TautDB** or a confusingly similar name (for example *TautDB Pro*, *TautDB Plus*, *TautDB Enterprise*, *Taut DB*) as the name of another product, service, company, or domain.
- Selling a product or service in a way that suggests it is official, endorsed, or certified by the TautDB project.
- Changing the logo, or using it as part of another logo.

## If you fork TautDB

Forks are welcome under the Apache License 2.0. Before you distribute one:

1. Pick a different name and replace the logo and application icons.
2. Change the bundle identifier in `tautdb/src-tauri/tauri.conf.json` so your build does not share the official app's Keychain entries, data directory, or updates.
3. Point the auto-updater (`plugins.updater`) at your own release feed and signing key, or turn it off.
4. Keep the `LICENSE` file and the existing copyright notices, as the Apache License requires.
5. You may say your project is "based on TautDB" or "a fork of TautDB".

## Official sources

Official TautDB releases are published only at [github.com/kakeru007/TautDB/releases](https://github.com/kakeru007/TautDB/releases). Releases are signed for the built-in auto-updater, and the updater refuses any release whose signature does not match.

## Questions

To ask for permission or report misuse, open an issue using the **Services & support** template and choose *Trademark / permission*. Do not include confidential information in the public issue; the maintainer will continue the conversation privately.
