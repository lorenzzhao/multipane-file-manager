# Publishing on Google Play

State of the rules: 29 December 2026. Google changes them; the Play Console is what counts. Not legal advice.
Everything assumes a free app without advertising or purchases. Earning money with it changes the trader status, the
address shown in the store, and possibly the liability.

## Steps
1. Play Console account: developer name **Glutton Vulture**, registration fee, identity check. Declare the trader status (Account details → About you).
2. Create the upload key once: `packaging/build-play.sh --new-key`. Back up the file and the password.
3. Create the app: name from `listing-en.md`, language English (US), app, free. **The app ID `com.gluttonvulture.mpfm` is fixed
   with the first upload.**
4. Accept Play App Signing: Google keeps the final key, the upload key only proves who uploads.
5. Build the bundle: `packaging/build-play.sh` → `dist/mpfm-android_<version>_play.aab`. Every upload needs a
   higher version in `Cargo.toml` (it sets name and code of the Android version too).
6. Fill in the declarations (below) and the store listing (`listing-en.md`, `listing-de.md`, `graphics/`).
7. Internal test, then closed test. Personal accounts created after 13 November 2023 need 12 testers who stay for 14 days in a
   row before they may apply for production.
8. Apply for production access, then publish.

A version installed from GitHub has a different signature. It must be uninstalled before the Play version can be installed.

## App content (answers)
| Form | Answer |
|---|---|
| Privacy policy | https://github.com/lorenzzhao/multipane-file-manager/blob/main/PRIVACY.md |
| Ads | No |
| App access | All functions are available without special access. Note for the review: network shares need a server of the user; nothing is hidden behind it. |
| Content rating | Category utility; all questions "No" |
| Target audience | 18 and over, or 13 and over; not aimed at children |
| News, health, finance, government app | No |
| Data safety: does the app collect or share user data? | No. Files go to a server or an app only when the user starts it; nothing goes to the developer. |
| Category | Tools |

## Declaration: all files access (`MANAGE_EXTERNAL_STORAGE`)
- Use: **File management** (core function).
- Text: *The app is a file manager with two panes. Its only purpose is to browse, copy, move, rename, delete, search,
  compare and archive files of any type in all folders of shared storage, including folders created by other apps.*
- Why not the Storage Access Framework or MediaStore: *MediaStore covers only media files. The Storage Access Framework
  needs a separate choice for every folder tree, does not allow the root folder or Download, and gives no file paths, which
  the archive, checksum, search and compare functions need. Without this permission the app cannot do its main job.*
- Video: open the app, show the explanation and the permission page, then copy a file from one pane to the other.

## Declaration: foreground service, type data sync
- Use: network upload/download and local import/export, started by the user.
- Text: *When the user taps Copy, Move or Delete, the transfer to or from the device or the user's own SMB server continues while the app
  is in the background. It ends when the job is done or cancelled. If it were interrupted, files would be missing or incomplete at the target.*
- Video: select a large file, tap Copy, show the progress and Cancel, switch to another app and come back.
- Playing a video from a share uses the same service. Google may ask why; describe it as the download of the file the user opened.

## Encryption (US export rules)
The app contains standard encryption (AES, for SMB and stored passwords) from public open-source libraries, and its own
source is public. Not clarified here: whether a notification to the US authority BIS is needed. Check before confirming the export declaration.
