## Components of the Android app

The Android package bundles, besides the Rust crates listed above, these libraries, all licensed under the
Apache License 2.0 (text above):

- Kotlin standard library and kotlinx.coroutines (JetBrains).
- AndroidX libraries: Activity, Core, Lifecycle, Savedstate and their dependencies (Google).
- Jetpack Compose (UI, Foundation, Material 3, Animation, Runtime) (Google).
- SMBJ (Samba/SMB client, Apache-2.0) with asn-one (Apache-2.0) and mbassador (MIT).
- Guava 18, Apache Commons IO and Commons Lang 3 (Apache-2.0), pulled in by the DCE/RPC library below.
- rapid7 `dcerpc` (share listing over DCE/RPC, BSD-3-Clause, Copyright (c) Rapid7, Inc.).
- Bouncy Castle `bcprov` (MIT licence, Copyright (c) The Legion of the Bouncy Castle Inc.).
- SLF4J API (MIT licence, Copyright (c) QOS.ch).

The app runs on the Android operating system of the device, which is not part of this package.
