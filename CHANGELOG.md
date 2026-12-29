# Changelog

## [1.9.0](https://github.com/osmund-os/obuntu/compare/v1.8.0...v1.9.0) (2026-12-29)


### Features

* **android:** add optional open-source Android app stores (F-Droid, Aurora, Obtainium) ([a8fd149](https://github.com/osmund-os/obuntu/commit/a8fd149fe476969511895a6c5c1b1eeea38251c7))
* **android:** optional open-source Android app stores (F-Droid, Aurora Store, Obtainium) ([0f59816](https://github.com/osmund-os/obuntu/commit/0f5981678d873d83e6b547e6597018a4a9ae24ff))
* **apt:** auto-migrate existing obuntu.dev APT sources to osmund.uk on upgrade ([7496b52](https://github.com/osmund-os/obuntu/commit/7496b529be16fe54dc39bf807139c376f732d8a5))
* **benchmarks:** repeatable speed tests and public benchmarks page ([0252e7b](https://github.com/osmund-os/obuntu/commit/0252e7bd87616fcbfdea1ae6fad0ca6a7e891402))
* **brand,themes:** add OSmund Admiralty & White Cliffs themes and refresh site with OSmund branding ([88eb8af](https://github.com/osmund-os/obuntu/commit/88eb8af1f2269830429d96236e637d69403974c7))
* **enterprise:** enforce per-user camera and microphone access at the kernel ([b3ec4d4](https://github.com/osmund-os/obuntu/commit/b3ec4d42aef110e07635dfb2005b57afa90e5dc0))
* **enterprise:** enforce per-user camera and microphone access at the kernel ([6db3337](https://github.com/osmund-os/obuntu/commit/6db333771256c77d5712a3b26da3be36bd8490fa))
* **enterprise:** expose roles and permissions in Samba/Windows GPO ADMX templates ([8388232](https://github.com/osmund-os/obuntu/commit/8388232abc441963d3c929a01d81dc3770456828))
* **enterprise:** expose roles and permissions in Samba/Windows GPO ADMX templates ([f119683](https://github.com/osmund-os/obuntu/commit/f119683e989f04ecd183dc2ef0017c9856c8a7ae))
* **hardware:** check my hardware, and a public page of tested computers ([f60527d](https://github.com/osmund-os/obuntu/commit/f60527d86245d09856854d9e122ead24a542fabc))
* **mac-aot:** merge Patch 10 (Maccy, IINA, Stats, SwiftData) and guard bridged heap checks ([eefb92c](https://github.com/osmund-os/obuntu/commit/eefb92c4ba02f516169d328369b95bb365fb3f38))
* **models:** obuntu-model-fetch pilot downloads Actor Pro 4B (GRPO v7) ([#380](https://github.com/osmund-os/obuntu/issues/380)) ([d400eb9](https://github.com/osmund-os/obuntu/commit/d400eb9d895138b3da69d588a559b91f5e299d77))
* **models:** pin Obuntu Screen Vision v2 (OCR v2 7-bit QDQ) in obuntu-model-fetch ([#371](https://github.com/osmund-os/obuntu/issues/371)) ([44530ee](https://github.com/osmund-os/obuntu/commit/44530ee59909c9eb1fd207bfa4496c788420d207))
* **models:** pin Obuntu Verifier v2 in obuntu-model-fetch ([#366](https://github.com/osmund-os/obuntu/issues/366)) ([1e9fe3e](https://github.com/osmund-os/obuntu/commit/1e9fe3e71165fef231cca8827c3944dcdb01b61c))
* **models:** pin S1 v4 release (traps, intent-kinds, ensemble KD + RLVR) ([#363](https://github.com/osmund-os/obuntu/issues/363)) ([e83b1ff](https://github.com/osmund-os/obuntu/commit/e83b1ff70a207b598bca1eab3b852c9668f092ee))
* **phone:** optional 24h pairing cooling-off and WebAuthn user-verification ([249bdc2](https://github.com/osmund-os/obuntu/commit/249bdc2c018184564172822e97d4ee0a0c3bf120))
* **phone:** optional 24h pairing cooling-off and WebAuthn user-verification ([2c781ad](https://github.com/osmund-os/obuntu/commit/2c781ad6825f67943c0a94059db6d594b52df19b))
* **phone:** virtual Hyprland screen shaped for the phone ([ebd87cf](https://github.com/osmund-os/obuntu/commit/ebd87cf18f8ce05bc94e70af6013b01e8ca628e3))
* **pilot:** ask where to click in the actor's own words, planning unchanged ([52ac8cf](https://github.com/osmund-os/obuntu/commit/52ac8cfa75999409ef2dfb1e0ecf2f2a83f9bdde))
* **pilot:** ask where to click in the actor's own words, planning unchanged ([b2787e8](https://github.com/osmund-os/obuntu/commit/b2787e8bdc0d13496c1c485d87fc1aae0d0e44a5))
* **pilot:** better click-retry matching and pixel-confirmed no-effect feedback ([f504ad0](https://github.com/osmund-os/obuntu/commit/f504ad013e66f04ca9523d072ec6b20456cd4fa2))
* **pilot:** better click-retry matching and pixel-confirmed no-effect feedback ([d41336c](https://github.com/osmund-os/obuntu/commit/d41336c601ee326d20ad3c3a46fc3b9f44877ba9))
* **pilot:** configurable observation history window (k) and local-VLM token usage ([#375](https://github.com/osmund-os/obuntu/issues/375)) ([2ea6506](https://github.com/osmund-os/obuntu/commit/2ea6506f4d7a511f53ac81f0e09ffe8244b71300))
* **pilot:** drop dead browser pointer retries, double-click retry in file managers, list valid actions ([e2f1989](https://github.com/osmund-os/obuntu/commit/e2f19898a03ae710c1528ca3ab4de027dfd24e1a))
* **pilot:** drop dead browser pointer retries, double-click retry in file managers, list valid actions on error ([964306d](https://github.com/osmund-os/obuntu/commit/964306d5505298717eb995401762c499ce16cd32))
* **pilot:** enable accessibility-first click grounding, snap, and retry by default ([#374](https://github.com/osmund-os/obuntu/issues/374)) ([61d00a0](https://github.com/osmund-os/obuntu/commit/61d00a0beacc2cc5f8960fc867fffb0ea31a37cd))
* **pilot:** local CPU-only episodic memory with hard Teams and privacy gate ([#376](https://github.com/osmund-os/obuntu/issues/376)) ([1d9213b](https://github.com/osmund-os/obuntu/commit/1d9213bc8163f62418a1d70c1b1945f5e0bfe2a6))
* **pilot:** obuntu-inferd in its own folder, with newer llama.cpp libraries ([#390](https://github.com/osmund-os/obuntu/issues/390)) ([ab646b2](https://github.com/osmund-os/obuntu/commit/ab646b2aee29387aaf72084cd85d29077df1bc6c))
* **pilot:** opt-in adaptive vision resolution and dirty-region frame diffing ([d370bc2](https://github.com/osmund-os/obuntu/commit/d370bc2f061e9a4f5848dcd9597f5572394b21fe))
* **pilot:** opt-in adaptive vision resolution and dirty-region frame diffing ([c2d802f](https://github.com/osmund-os/obuntu/commit/c2d802f08f41dca794cff887acc5075a80169809))
* **pilot:** opt-in CPU-floor-first escalating provider wrapper ([d9d7550](https://github.com/osmund-os/obuntu/commit/d9d7550c018c5633013e4e08e2cce6349db827a3))
* **pilot:** opt-in CPU-floor-first escalating provider wrapper ([8c1a306](https://github.com/osmund-os/obuntu/commit/8c1a3062c1be4672dd996e74040b72fd27317361))
* **pilot:** type into the field the model names, and act when asked twice ([7777888](https://github.com/osmund-os/obuntu/commit/77778885734938f37e20b835cc5b9153af3842c8))
* **pilot:** typing needs a field with the keyboard, or the model is told ([763ce64](https://github.com/osmund-os/obuntu/commit/763ce648b001565f5c6bdb391068f14421048750))
* **pilot:** typing needs a field with the keyboard, or the model is told ([fd4c667](https://github.com/osmund-os/obuntu/commit/fd4c6675ab6cef46717751af77d9af4e8e29db1c))
* **security:** Qualys Cloud Agent on-demand mode to save idle RAM ([a689dcf](https://github.com/osmund-os/obuntu/commit/a689dcf0ddbb77731d7ba82e5304439bc7c29c57))
* **system:** add laptop disk-space guardrail and automatic post-merge worktree cleanup ([2b30121](https://github.com/osmund-os/obuntu/commit/2b30121d35c4783aa17c722a1e76e659859ef8a8))
* **system:** add laptop disk-space guardrail and automatic post-merge worktree cleanup ([048aafc](https://github.com/osmund-os/obuntu/commit/048aafcf3d889b1c94523448784f67641a750c7e))
* **tailscale:** connect multiple isolated Tailscale accounts at the same time ([b364be6](https://github.com/osmund-os/obuntu/commit/b364be618a492d80b4cfd1f482b5a0669596b7a9))
* **theme:** install the themes people share for Omarchy from their Git address ([395672d](https://github.com/osmund-os/obuntu/commit/395672d37ef15c4a0f0d49af572caaa0b9fdb064))
* **theme:** install the themes people share for Omarchy from their Git address ([e77dfd8](https://github.com/osmund-os/obuntu/commit/e77dfd80643e0abe781f5c6c064dbf58f35af8ca))
* **themes:** keep desktop background when switching colour themes ([46e7c85](https://github.com/osmund-os/obuntu/commit/46e7c85dc78eaed6a88ea9cefe4b7a104e1204d2))
* **themes:** keep desktop background when switching colour themes ([b9fb686](https://github.com/osmund-os/obuntu/commit/b9fb6866f9e60197a3f43510929c817e98406bee))
* **themes:** Liquid Glass, dark and light, with optional glass surfaces ([22f8008](https://github.com/osmund-os/obuntu/commit/22f80081fc1758fe80cd530a1790ef7716952339))
* **themes:** Liquid Glass, dark and light, with optional glass surfaces ([dd250bf](https://github.com/osmund-os/obuntu/commit/dd250bf9ad568cffa94e6ad23a95b4f882f4fbe8))
* **themes:** physical liquid-glass optics, floating glass bar, and prismatic rims ([097b1df](https://github.com/osmund-os/obuntu/commit/097b1dfaf25f38b54bc5a1da5f5e7e986c7cb1fb))
* **themes:** physical liquid-glass optics, floating glass bar, and prismatic rims ([d0feb9f](https://github.com/osmund-os/obuntu/commit/d0feb9f08688ca087245a0eefc1a35df772fc04b))
* **voice:** spoken replies in the user's language, with a guard against Pokka run-ons ([#326](https://github.com/osmund-os/obuntu/issues/326)) ([0eb1f1a](https://github.com/osmund-os/obuntu/commit/0eb1f1a660beeb6777035279a693d44382a0655a))
* **winapp:** add optional winget-pkgs Windows store and VM Microsoft Store launcher ([8a8e0a8](https://github.com/osmund-os/obuntu/commit/8a8e0a8e043ca69b32a4b2194169e79e9a8d7721))
* **winapp:** optional Windows app store (winget-pkgs SHA-256 catalog + VM Microsoft Store) ([080ed47](https://github.com/osmund-os/obuntu/commit/080ed476432373b21b37d6ceed367338b46748bb))


### Bug Fixes

* **ai-hub:** find the AI Hub's window through Hyprland itself ([00f1b05](https://github.com/osmund-os/obuntu/commit/00f1b0537fa0e6c6540d398c354a54d0651adf4a))
* **ai-hub:** opening the AI Hub while it was minimised left it on the hidden shelf ([3e194dd](https://github.com/osmund-os/obuntu/commit/3e194dd9860bbea7e7df3279eea94e72dc585898))
* **ai-hub:** opening the AI Hub while it was minimised left it on the hidden shelf ([22491f0](https://github.com/osmund-os/obuntu/commit/22491f035ea8b2792af82bc1f8b9e9e55e1eb87e))
* **ai:** 629 lines of "Schema error" each time a small model was opened ([acba92c](https://github.com/osmund-os/obuntu/commit/acba92cfa39dd36a932beaba4ddbf1a2b436a846))
* **ai:** 629 lines of "Schema error" each time a small model was opened ([1a681a1](https://github.com/osmund-os/obuntu/commit/1a681a10289970bc066ae1c9bf93209c6740676f))
* **ai:** detect AppImage and desktop-installed T3 Code in agents status ([2608651](https://github.com/osmund-os/obuntu/commit/26086514ae75ea0e1985271841d51c6694fec57a))
* **ai:** detect AppImage and desktop-installed T3 Code in agents status ([a392338](https://github.com/osmund-os/obuntu/commit/a39233873d070bfb61fc9be324c80938c0d557dd))
* **ai:** the AI sandbox had no internet even with "Allow network" on ([9848e60](https://github.com/osmund-os/obuntu/commit/9848e60c7bd1301785753b2dcb14f3d91e2f62ce))
* **ai:** the AI sandbox had no internet even with "Allow network" on ([da563de](https://github.com/osmund-os/obuntu/commit/da563de99931f169ea4911fdd5eca2f97b006f8b))
* **android:** offer Waydroid setup from store GUI, enforce HTTPS redirects, wrap stream errors ([814dec6](https://github.com/osmund-os/obuntu/commit/814dec68b709ccee450db421d02fccff5173eca0))
* **android:** rename ScreenActivity.screenTexture to avoid shadowing TextureView.surfaceTexture ([f109114](https://github.com/osmund-os/obuntu/commit/f109114e9ff1dbf15fdab973086bbccc86e4aad6))
* **apps:** Pi installs from its new package and existing installs move over ([a41d938](https://github.com/osmund-os/obuntu/commit/a41d938e7148c719992ff70b39679e38d2dc630c))
* **apps:** Pi installs from its new package and existing installs move over ([2a9e2e3](https://github.com/osmund-os/obuntu/commit/2a9e2e301fe966a4508423d3fe6cbd3afee863e8))
* **ci:** run unit-tests natively on ubuntu-latest to avoid ECR pull limits ([2c47ff2](https://github.com/osmund-os/obuntu/commit/2c47ff28867b690394ec81276d916f395afa759b))
* **ci:** run unit-tests natively on ubuntu-latest to avoid ECR pull limits ([0d8ae37](https://github.com/osmund-os/obuntu/commit/0d8ae3777641d5d8ff1e342463014e00aa1211cf))
* **computer:** AI agents could only see the top bar, not the dock or Obuntu's panels ([696bdb8](https://github.com/osmund-os/obuntu/commit/696bdb89452551d64994e8831e79936d59c60b14))
* **computer:** AI agents could only see the top bar, not the dock or Obuntu's panels ([603cbd3](https://github.com/osmund-os/obuntu/commit/603cbd37eaac3f0b4afc9c2d1e74aec873bc5500))
* **computer:** an agent's keys went to the app under a password prompt or the dock's picker ([0bac87a](https://github.com/osmund-os/obuntu/commit/0bac87ac69b1a60f5ef4eaa37726923fe74a2385))
* **computer:** an agent's keys went to the app under a password prompt or the dock's picker ([79afbb4](https://github.com/osmund-os/obuntu/commit/79afbb4fbd5d0afa9141282c226f591a2993a687))
* **computer:** many open tabs no longer push the page off the element list ([b9bd36b](https://github.com/osmund-os/obuntu/commit/b9bd36b6cc1bc26451e020cbcc71dd74a52463f0))
* **computer:** many open tabs no longer push the page off the element list ([8f6eb59](https://github.com/osmund-os/obuntu/commit/8f6eb59474db05b41e8a6552e6aad1c664717912))
* **computer:** scrolling works in Chromium browsers ([8cd4db0](https://github.com/osmund-os/obuntu/commit/8cd4db059ffd09cef72be994de2c70e28c05be90))
* **computer:** scrolling works in Chromium browsers ([64346f8](https://github.com/osmund-os/obuntu/commit/64346f89552978be7a615a50e14fe2aa877aed45))
* **computer:** virtual mouse events carry the system clock, so GTK menu items can be clicked ([91a64a1](https://github.com/osmund-os/obuntu/commit/91a64a1e1813935fdf6e27e1f2e05b9cd0d7e538))
* **computer:** virtual mouse events carry the system clock, so GTK menu items can be clicked ([81a28e4](https://github.com/osmund-os/obuntu/commit/81a28e472f76710b09ab01c886fed78d68686dd2))
* **desktop:** many apps had a blank icon in the launcher, app grid and dock ([12d9d69](https://github.com/osmund-os/obuntu/commit/12d9d69fb5a1d84f4abc4d45d429cc47e083e41f))
* **desktop:** many apps had a blank icon in the launcher, app grid and dock ([a26a736](https://github.com/osmund-os/obuntu/commit/a26a736c3a92e0f3889b523e44345267e5f97615))
* **desktop:** menu rows now report their width, so the menu really grows ([f3f735f](https://github.com/osmund-os/obuntu/commit/f3f735fced325a2978b636bdd5b068db25ede1f8))
* **desktop:** the longest row of the right-click menu ran into its edge ([d039ca8](https://github.com/osmund-os/obuntu/commit/d039ca89e96b5512625d8fcf716df5b75d9f0ab4))
* **desktop:** the longest row of the right-click menu ran into its edge ([569e82c](https://github.com/osmund-os/obuntu/commit/569e82c05cd358636ca610d4baa5c31adfc4a2ff))
* **display:** the Displays panel no longer opens with the keyboard on the screen's switch ([46f6963](https://github.com/osmund-os/obuntu/commit/46f6963889bba60c4e8dac07ffcba3fee53e3e34))
* **enterprise:** export ADMX/ADML and effective fields for new phone policy keys ([be30705](https://github.com/osmund-os/obuntu/commit/be3070584e3ced513844c5c0076e621457b20d88))
* **flea:** Tailnet shows only the machines that are online ([28e36cc](https://github.com/osmund-os/obuntu/commit/28e36cc3b9e3a3ad40b6f14ed612ea6b298a49cd))
* **flea:** Tailnet shows only the machines that are online ([812b192](https://github.com/osmund-os/obuntu/commit/812b192e5927fc3a133255ab2333e8de56949c80))
* **forms:** keep tall native forms clear of the top bar and dock ([535345d](https://github.com/osmund-os/obuntu/commit/535345dc80f60a135af5fc04e2f2bdbe66467151))
* **forms:** keep tall native forms clear of the top bar and dock ([4d91c68](https://github.com/osmund-os/obuntu/commit/4d91c6877b49798c1fa79f77a350c458d626b90e))
* **greptile:** align PHONE-COMPANION-PHASE2 description with doc content ([c05cbf0](https://github.com/osmund-os/obuntu/commit/c05cbf0df66c1c044a07a839279007a4f676e71b))
* **hardware:** show the found parts in the window's text box ([9342f2f](https://github.com/osmund-os/obuntu/commit/9342f2f57996ba29ddb62754b81d18ef873dd94f))
* **launcher:** the first app opened after signing in appeared on another workspace ([53cfbad](https://github.com/osmund-os/obuntu/commit/53cfbadebc552a3b07ca025005133b6c1f7acd15))
* **launcher:** the first app opened after signing in appeared on another workspace ([6669756](https://github.com/osmund-os/obuntu/commit/6669756a8941e6e1b23f9d60086156d08dfd8b24))
* **launcher:** the pin button covered the end of an app's description ([3e3790b](https://github.com/osmund-os/obuntu/commit/3e3790be12a6a81bb65721948d3216432cd23b85))
* **launcher:** the pin button covered the end of an app's description ([b92a721](https://github.com/osmund-os/obuntu/commit/b92a721c94b756a3903bbba70f011c6a0eb2cf8e))
* **logrotate:** a fail2ban that is switched off no longer fails log rotation ([6a2ac88](https://github.com/osmund-os/obuntu/commit/6a2ac88d6472bdd19fb8b77989dbbc6dd18f6aa0))
* **mac-aot:** address all PR [#157](https://github.com/osmund-os/obuntu/issues/157) review findings ([6c839c7](https://github.com/osmund-os/obuntu/commit/6c839c75f7edbc79e6f30596b113568ff6c21513))
* **mac-aot:** assign unique image_id and bind ARM64 GOT slots in dlopen_guest ([3c14b06](https://github.com/osmund-os/obuntu/commit/3c14b06b15d71ca1e2d1ff1cc13ed034682973af))
* **mac-aot:** isolate generic archive installs and distinct external app launchers ([d3b268e](https://github.com/osmund-os/obuntu/commit/d3b268eaac9e6343f06b0c31457b82b50accb50c))
* **mac-aot:** persist CLI bottles in Cellar and clean up AOT launchers on remove ([fdf37c5](https://github.com/osmund-os/obuntu/commit/fdf37c5371e912fd5260782aaa9c6d04478fde96))
* **memory:** use soft MemoryHigh and wider MemoryMax/SwapMax on 64G+ app.slice ([e1fb825](https://github.com/osmund-os/obuntu/commit/e1fb8251be437e2ea4b4db50131e4bf8b343dbc6))
* **memory:** use soft MemoryHigh and wider MemoryMax/SwapMax on 64G+ app.slice ([414f16e](https://github.com/osmund-os/obuntu/commit/414f16edd02731d66238b2527040c59ada6a46ac))
* **need:** handle --help and missing arguments cleanly ([e16e9cc](https://github.com/osmund-os/obuntu/commit/e16e9ccb720d7ae252c44e26799ae27444c070b7))
* **need:** handle --help and missing arguments cleanly ([304b339](https://github.com/osmund-os/obuntu/commit/304b339c21b199dc01d70bfd6a3f3380032a904c))
* **network:** choosing a DNS provider failed when IPv6 is link-local only ([1c0af7a](https://github.com/osmund-os/obuntu/commit/1c0af7a10ac6b6f5bf392aaf5aec4fee8fd41126))
* **network:** choosing a DNS provider failed when IPv6 is link-local only ([8024512](https://github.com/osmund-os/obuntu/commit/80245127fdd47f221fe160aff90efd47207357bd))
* **network:** the Network panel opened with the keyboard on Aeroplane mode ([7374087](https://github.com/osmund-os/obuntu/commit/7374087b76d604fd6a8689381714fe0c5f20fb52))
* **network:** the Network panel opened with the keyboard on Aeroplane mode ([3ba560c](https://github.com/osmund-os/obuntu/commit/3ba560c39c2544c48cab4fea82eb781dd7a8b1bc))
* **phone-view:** address review findings on expiry, privacy layers, input stop/chunking, FLAG_SECURE, and host cache ([7e0a94c](https://github.com/osmund-os/obuntu/commit/7e0a94cda32ea3f42f6afdcc97e3d05ca30121a5))
* **phone-view:** fresh Surface per MediaCodec lifecycle, low-latency fallback, -D 2s keyframes, and skip NVIDIA VA-API nodes ([5392d3a](https://github.com/osmund-os/obuntu/commit/5392d3ac1536bc307efb1b124153ceda8ff2b1f3))
* **phone-view:** stop transient wf-recorder units cleanly with SIGINT and 3s timeout ([8ecd39a](https://github.com/osmund-os/obuntu/commit/8ecd39ad355db3de049cade7a96a2f521b53f4ac))
* **pilot:** disable thinking and normalize /v1/chat/completions for CPU-first tier ([acff746](https://github.com/osmund-os/obuntu/commit/acff74615d2690794d6286b47fd422b9e41a95da))
* **pilot:** enforce loopback CPU-only endpoint and num_gpu=0 for CPU-first tier ([bf07c97](https://github.com/osmund-os/obuntu/commit/bf07c97f47f8572c2179a38e4653d115e0a108ff))
* **pilot:** ignore current top-bar readouts in the step verifier ([f001490](https://github.com/osmund-os/obuntu/commit/f0014901bd6bda9e422946f25ef0de33e8b4b396))
* **pilot:** ignore current top-bar readouts in the step verifier ([e7c78a0](https://github.com/osmund-os/obuntu/commit/e7c78a04debddf511af6d330601cc60612bedd26))
* **pilot:** restrict adaptive downscaling to normalized backends, interactive elements, and log hint in frame ([fdf9b29](https://github.com/osmund-os/obuntu/commit/fdf9b298ca2a6149e15aaab8bf08557005819379))
* **pilot:** scroll inside the active window instead of a tiling gap ([4aaf7b4](https://github.com/osmund-os/obuntu/commit/4aaf7b45506b0c11e5b101c58b90d45ebcf3a45e))
* **pilot:** scroll inside the active window instead of a tiling gap ([cd03f3c](https://github.com/osmund-os/obuntu/commit/cd03f3c90a924119cc262ca5969c805f73e966d1))
* **podman:** containers find each other by name (install aardvark-dns) ([d39038e](https://github.com/osmund-os/obuntu/commit/d39038eddb5d1a7ee3b187e23a09fb565976b682))
* **portal:** the document portal comes back by itself after it was stopped ([93706c0](https://github.com/osmund-os/obuntu/commit/93706c08415bf88d6c2141ac73c96ad018c90441))
* **setup:** wire opt-in PAM U2F profile, backup key append, and sign-in tests ([507aafb](https://github.com/osmund-os/obuntu/commit/507aafbc26ba4defc922a748b55176ebc92b6605))
* **setup:** wire opt-in PAM U2F profile, backup key append, and sign-in tests ([da2bfa6](https://github.com/osmund-os/obuntu/commit/da2bfa6bffef338a57c8c52a9e3b76799a010307))
* **themes:** glass goes solid in Power saver, however it was switched on ([06fc4c1](https://github.com/osmund-os/obuntu/commit/06fc4c196f996be464dddc6626cde52b7dea4be3))
* **themes:** soften the card shadow's outer edge on glass themes ([561b33b](https://github.com/osmund-os/obuntu/commit/561b33b50d6baf348fe550263e4be47de37605bd))
* **voice:** do not overwrite live listener state during --dry-run ([9008b0c](https://github.com/osmund-os/obuntu/commit/9008b0c25b959339e6447d9ed4a0dd57cc77c07f))
* **voice:** do not overwrite live listener state during --dry-run ([865e873](https://github.com/osmund-os/obuntu/commit/865e87350b0a5775bd579c167e3d4267505c8306))
* **voice:** the voice service never knew that a text box or password box was focused ([020da26](https://github.com/osmund-os/obuntu/commit/020da261c38af2e8fa048b1d01bc72a24b352122))
* **voice:** the voice service never knew that a text box or password box was focused ([2cedf70](https://github.com/osmund-os/obuntu/commit/2cedf70e7c7b3f208f718730ffa14c54e84018ae))
* **vpn:** an imported .ovpn that keeps out of other traffic took all of it ([d4c7042](https://github.com/osmund-os/obuntu/commit/d4c7042268386c41100eb355d2b93be90f57a974))
* **vpn:** an imported .ovpn that keeps out of other traffic took all of it ([5a8e9f9](https://github.com/osmund-os/obuntu/commit/5a8e9f978d72c254961bc4f58dc80c17324e87cd))
* **winapp:** fix store install backend call, YAML nesting, semver sort, and policy parity ([08333cc](https://github.com/osmund-os/obuntu/commit/08333cc79eca2cc7c94334b0efb242aca5631624))
* **winapp:** preserve explicit allow_windows_store across merged policy files ([d0f15c4](https://github.com/osmund-os/obuntu/commit/d0f15c4d5de1dfd8d604d0c2507e53d50dc565f9))
* **windows:** a window opened on an all-floating workspace covered the whole screen ([7cc5b73](https://github.com/osmund-os/obuntu/commit/7cc5b7347407967638716711b56b62cc60383a0d))
* **windows:** a window opened on an all-floating workspace covered the whole screen ([dd06fda](https://github.com/osmund-os/obuntu/commit/dd06fda657ee9d577d60e8f940006851e7d4aa02))


### Performance Improvements

* **boot:** drastically faster boot (Plymouth handoff, /boot automount, lean zstd-3 initrd, kdump skip) ([fbf27a7](https://github.com/osmund-os/obuntu/commit/fbf27a72bda8aef0460c0e5d0af3a2f9cc61793a))
* **boot:** instant Plymouth handoff, on-demand /boot automount, lean zstd-3 initrd, and kdump skip ([2bfd1db](https://github.com/osmund-os/obuntu/commit/2bfd1db938ac299efd518a66bb41252a2cce7a34))
* **idle:** cut idle CPU and wakeups in keep-awake, phone companion, and window gestures ([334e1cc](https://github.com/osmund-os/obuntu/commit/334e1cce68b186d233bb4487a0ebee7c8bf61a5c))
* **idle:** cut idle wakeups in keep-awake, phone companion, and window gestures ([4a74a37](https://github.com/osmund-os/obuntu/commit/4a74a37f1c5847e8c05465b6e42f87cca0661e5e))
* **idle:** skip Tailscale peer probing when Flea lists Tailnet and relax background timers ([10554c4](https://github.com/osmund-os/obuntu/commit/10554c48108c3a0aac75b7be42dd9fecfe4c4eb7))
* **idle:** skip Tailscale peer probing when Flea lists Tailnet and relax background timers ([c2f83d2](https://github.com/osmund-os/obuntu/commit/c2f83d280f7ee3d9cdd77bc65d94202514139a25))
* **mac-aot:** optimize ARM64 AOT, ObjC/Swift dispatch, and CG/SwiftUI for Linux ([2e57f8b](https://github.com/osmund-os/obuntu/commit/2e57f8bfb30feaae6fb28bdfbbbe67a0e554ecdc))
* **shell:** show top bar and dock first, load overlays right after ([fcd2be1](https://github.com/osmund-os/obuntu/commit/fcd2be1139fee3d37e51d4036c5ffe3cd1cca308))


### Documentation

* **hardware:** camera, touchpad and speakers confirmed on the Precision 7680 ([ac49e02](https://github.com/osmund-os/obuntu/commit/ac49e02b6b260da71464dca21ffbfd057a2864ab))
* **status:** 17 features checked on the laptop, not only in the test VM ([a46aaf2](https://github.com/osmund-os/obuntu/commit/a46aaf2612e4b34fd2883dd5600b79706b40e289))
* **status:** 17 features checked on the laptop, not only in the test VM ([107e0a5](https://github.com/osmund-os/obuntu/commit/107e0a56c2a4bb3b1ddfceac5b92c2a05f67c7a3))
* **status:** 26 more features checked on the laptop ([799eab5](https://github.com/osmund-os/obuntu/commit/799eab56b452b0c4a3db2ccb8128154d05351c9e))
* **status:** 26 more features checked on the laptop ([d8480ae](https://github.com/osmund-os/obuntu/commit/d8480aeb055f4420d8d8c9312952d9b1fe28d572))
* **status:** 3 newly merged features verified on the laptop ([f2911d0](https://github.com/osmund-os/obuntu/commit/f2911d056c27912a24dee2f87c26e726aa15394b))
* **status:** 3 newly merged features verified on the laptop ([eac8bd9](https://github.com/osmund-os/obuntu/commit/eac8bd93e7e24f3c00dcd97e299c90f534ebe8c9))
* **status:** 4 more features verified on the laptop ([19d74ed](https://github.com/osmund-os/obuntu/commit/19d74edf0395cc4198d292638e7994d28d87418c))
* **status:** 4 more features verified on the laptop ([a7b660a](https://github.com/osmund-os/obuntu/commit/a7b660a532fd2f98f25b067348e439026c4a03d6))
* **status:** 8 more features checked on the laptop ([ef574c3](https://github.com/osmund-os/obuntu/commit/ef574c3aeacae7dcdd7d9ae128b4e297f07e557d))
* **status:** 8 more features checked on the laptop ([94e1ecc](https://github.com/osmund-os/obuntu/commit/94e1eccb84361b7bcab895a62905e0349b5366cd))
* **status:** 8 more features verified on the laptop (batch 8) ([265c123](https://github.com/osmund-os/obuntu/commit/265c123dd991f6c473ef75996d5f7f03da551838))
* **status:** 8 more features verified on the laptop (batch 8) ([9fe04a8](https://github.com/osmund-os/obuntu/commit/9fe04a8917bd7fe399b63dfc1e8f8bf799ef3a1d))
* **status:** 8 visual features verified on the laptop ([0435ee4](https://github.com/osmund-os/obuntu/commit/0435ee40dc695d0a33c7be3094f58e062722fd24))
* **status:** 8 visual features verified on the laptop ([afa092e](https://github.com/osmund-os/obuntu/commit/afa092e86c4674910f059fa0bccf2a49b42fb933))
* **status:** 9 more features verified on the laptop ([6384f2b](https://github.com/osmund-os/obuntu/commit/6384f2b8ba8fc7923dde1bfc027970e40d197315))
* **status:** 9 more features verified on the laptop ([1e3e73b](https://github.com/osmund-os/obuntu/commit/1e3e73bcde4df4bbbae567f86e28a8e10dd9bacf))

## [1.8.0](https://github.com/obuntu-os/obuntu/compare/v1.7.0...v1.8.0) (2026-12-23)


### Features

* **flea:** ready for 0.6: test builds, bundled plugins, AirDrop switched off, no double Tailscale list ([e8bfa5e](https://github.com/obuntu-os/obuntu/commit/e8bfa5ef5b69fb9fc0cd27662f22f91cfd49a6c1))
* **pilot:** faster repeated wording on obuntu-inferd ([3ac06d2](https://github.com/obuntu-os/obuntu/commit/3ac06d201caa5d63809d1a4ce67d3ca0791c9d2e))
* **pilot:** faster repeated wording on obuntu-inferd ([669dbb4](https://github.com/obuntu-os/obuntu/commit/669dbb445310f12e8fcdfeec3d618766f5f7c17d))
* **pilot:** keep full-size frames per turn on disposable Gym VMs ([449963b](https://github.com/obuntu-os/obuntu/commit/449963b622b5d0605d393001542fe71c73d8d0b9))
* **pilot:** keep full-size frames per turn on disposable Gym VMs ([22a4f2c](https://github.com/obuntu-os/obuntu/commit/22a4f2c046dbb2d8019a9abbf6361485e1ff75a9))
* **site:** About page ([7a8f8e7](https://github.com/obuntu-os/obuntu/commit/7a8f8e7bb87ba308db8cb412df668b401b0eeb32))
* **site:** About page, linked from every footer ([c716bdc](https://github.com/obuntu-os/obuntu/commit/c716bdcd02aac48b0ae260110c20c947be1199cc))
* **site:** dark mode, and a design that mixes 1 and 2 ([ce191c9](https://github.com/obuntu-os/obuntu/commit/ce191c9e0715d08721e42e6898954b625890680f))
* **site:** dark mode, and a design that mixes 1 and 2 ([#275](https://github.com/obuntu-os/obuntu/issues/275)) ([8796a07](https://github.com/obuntu-os/obuntu/commit/8796a07f1b7dc5fbbd23e333a5b89bcd6c16371d))
* **site:** new visitors see design 1+2; only real choices are remembered ([16b1128](https://github.com/obuntu-os/obuntu/commit/16b11287d77c4a189b4ce608e457c1a8539a10db))
* **site:** one design, with a sharp vector header picture ([16487d7](https://github.com/obuntu-os/obuntu/commit/16487d7177bf0cbab728e0b98fc80fe861e9b67c))
* **site:** one design, with a sharp vector header picture ([#310](https://github.com/obuntu-os/obuntu/issues/310)) ([137ee0d](https://github.com/obuntu-os/obuntu/commit/137ee0dfb3c58d74879e3a9d62a6026a348e3742))
* **voice:** Pokka Mini as an optional voice for spoken replies ([#309](https://github.com/obuntu-os/obuntu/issues/309)) ([942e180](https://github.com/obuntu-os/obuntu/commit/942e180c50d2c99f5ed250c0e4a0b7d380d91b4b))
* **voice:** Pokka Mini is the default voice for spoken replies ([#311](https://github.com/obuntu-os/obuntu/issues/311)) ([318a0a2](https://github.com/obuntu-os/obuntu/commit/318a0a2dccd927eead183d35e7eb82827b425c29))


### Bug Fixes

* **ci:** ISO release stopped on files owned by root ([73b52f8](https://github.com/obuntu-os/obuntu/commit/73b52f80a790275e9579453b25e150fe21715197))
* **ci:** ISO release stopped on files owned by root ([6541104](https://github.com/obuntu-os/obuntu/commit/654110445e9241ab76f3dc13896cd25d2d39e16f))
* **flea:** Tailscale machines are listed once, under Tailnet, also when they are switched off ([e81b1b7](https://github.com/obuntu-os/obuntu/commit/e81b1b7201d121e682e4ab29de413abed856c756))
* **gestures:** stop at once, also when no window is in front ([686b6aa](https://github.com/obuntu-os/obuntu/commit/686b6aa578973ac1f8a57845519e80c798161b5b))
* **installer:** check the Wi-Fi password and the internet before erasing anything ([184b675](https://github.com/obuntu-os/obuntu/commit/184b67596b2012790c837aeb4dcfb7c249e52b5d))
* **installer:** check the Wi-Fi password and the internet before erasing anything ([06059ba](https://github.com/obuntu-os/obuntu/commit/06059ba1ea2d06f9adc1651b1caeea257b6cf5e2))
* **install:** new installs could not start after a kernel update ([c2e70f7](https://github.com/obuntu-os/obuntu/commit/c2e70f75a06d8257ee513102c8f55d75c1bb9bc6))
* **install:** new installs could not start after a kernel update ([4069705](https://github.com/obuntu-os/obuntu/commit/4069705c386753b42f96f4a4a7bb602945619c38))
* **llm:** Engram apply.sh refuses a tree with an older patch version ([#305](https://github.com/obuntu-os/obuntu/issues/305)) ([58ea952](https://github.com/obuntu-os/obuntu/commit/58ea952016719295dc38e36cb57f2802b5984d5b))
* **pilot:** read clicks where the on-device model dropped the y key ([5915ed0](https://github.com/obuntu-os/obuntu/commit/5915ed03b58d70eb112956ca0ef94c8f56ea3aeb))
* **pilot:** read clicks where the on-device model dropped the y key ([e27ac19](https://github.com/obuntu-os/obuntu/commit/e27ac190374907bd08a94d5d0713ee1cb9a103d2))
* **site:** load the new fonts, and show the desktop twice as fast ([de54083](https://github.com/obuntu-os/obuntu/commit/de54083638c81ec88825292ed3f425949717966c))
* **try:** the browser preview had no bar, dock or wallpaper ([f023498](https://github.com/obuntu-os/obuntu/commit/f023498825b2f38006ca9e88e662d128d596c9c7))
* **try:** the browser preview had no bar, dock or wallpaper ([cca2a62](https://github.com/obuntu-os/obuntu/commit/cca2a629fc53bd3c1988d76921557a941d4344ae))


### Performance Improvements

* **gestures:** rest while the mouse is still ([4b374bf](https://github.com/obuntu-os/obuntu/commit/4b374bf19f88c6543777b17065036bb33201a376))
* **llm:** Engram llama.cpp patch splits Vulkan matmuls from k = 1024 on NVIDIA ([#297](https://github.com/obuntu-os/obuntu/issues/297)) ([80aa98d](https://github.com/obuntu-os/obuntu/commit/80aa98d72209f64a3fb504241d0dd768c1b380e5))
* **try:** browser preview downloads less than half, bar and dock first ([b47de09](https://github.com/obuntu-os/obuntu/commit/b47de09b27fabd322f7118ecc504ce18600b4291))
* **try:** the browser preview downloads less than half and shows the bar and dock first ([80453a6](https://github.com/obuntu-os/obuntu/commit/80453a62437d37fd1831c366295cae4ac4034966))


### Documentation

* name the MITNC-1.0 licence everywhere ([88ddb05](https://github.com/obuntu-os/obuntu/commit/88ddb056e914f30135f181f4221e5c62d6258d73))
* name the MITNC-1.0 licence everywhere ([9cf056a](https://github.com/obuntu-os/obuntu/commit/9cf056a5bbe49da461d7cf76eea77c11607f447d))

## [1.7.0](https://github.com/obuntu-os/obuntu/compare/v1.6.0...v1.7.0) (2026-12-23)


### Features

* **agent-layer:** Chromium browsers expose their pages to AT-SPI when the layer is on ([9677adb](https://github.com/obuntu-os/obuntu/commit/9677adbf53218121bd34ff7c2ffc79a16cb3c8e5))
* **agent-layer:** Chromium browsers expose their pages to AT-SPI when the layer is on ([dfc66bc](https://github.com/obuntu-os/obuntu/commit/dfc66bc748e0dccfa310299aadf46882c4646879))
* **backports:** find fixes through Ubuntu's public CVE tracker, and by title in maintenance releases ([650f3e9](https://github.com/obuntu-os/obuntu/commit/650f3e9daff09e29cbf7ce43c2f3eb756c19c9c2))
* **computer:** focus the meant text field before a type with no position ([9b0cbba](https://github.com/obuntu-os/obuntu/commit/9b0cbbac71a56a2a8176c90ce05934cebb7ab071))
* **computer:** focus the meant text field before a type with no position ([053e93e](https://github.com/obuntu-os/obuntu/commit/053e93e13170c9cde6205d2aa719484bf834f689))
* **iso:** Obuntu without a desktop ([dbce4a6](https://github.com/obuntu-os/obuntu/commit/dbce4a6b376517355b5c2fe87e57f285baeef2d1))
* **iso:** Obuntu without a desktop ([8b5e21a](https://github.com/obuntu-os/obuntu/commit/8b5e21a0fcbcc2f1535aee5266dcb5bd98878283))
* **iso:** small 1.3 GB desktop image with a text installer ([ab6e21a](https://github.com/obuntu-os/obuntu/commit/ab6e21a90a10143c9e2664acffdc0d7cc6cb35da))
* **iso:** small netinstall image of the desktop with a text installer ([532a12a](https://github.com/obuntu-os/obuntu/commit/532a12a9a41e1b9c6cd85568caddfb770662cdc5))
* **llm:** Engram patch places the table on the first Engram layer's device ([#276](https://github.com/obuntu-os/obuntu/issues/276)) ([8f95ac5](https://github.com/obuntu-os/obuntu/commit/8f95ac5a286807305b2513e04610c85488aa3e87))
* **llm:** engram patch set quantises the Engram table to q4_0 natively ([#251](https://github.com/obuntu-os/obuntu/issues/251)) ([022bf0c](https://github.com/obuntu-os/obuntu/commit/022bf0c8ae77843aed6a26221cc50ba4d6005aa4))
* **llm:** opt-in llama.cpp patch sets; `engram` runs Llama + Engram GGUFs ([#243](https://github.com/obuntu-os/obuntu/issues/243)) ([081a540](https://github.com/obuntu-os/obuntu/commit/081a540158024880b55d6c4036817d87ff3b21c6))
* **malware:** Test my protection, with the harmless standard test file ([df516a4](https://github.com/obuntu-os/obuntu/commit/df516a484cfd35ae0d2a80eaf378e97c958f5128))
* **models:** download screen vision and the faster S1 from pinned releases ([#263](https://github.com/obuntu-os/obuntu/issues/263)) ([540aaae](https://github.com/obuntu-os/obuntu/commit/540aaaeff857256cad34f8e07f27c1815852deb1))
* **network:** several Tailscale accounts, switched from the panel ([277c726](https://github.com/obuntu-os/obuntu/commit/277c726efbdec362433be56f817febf4cd922ee7))
* **network:** several VPNs at once, each for all traffic or only its own network ([a430a99](https://github.com/obuntu-os/obuntu/commit/a430a9941f1938da9aea33c26e5986283522d968))
* **notifications:** clear one notification: Clear on hover, two-finger swipe, Delete, with Undo ([172c3b7](https://github.com/obuntu-os/obuntu/commit/172c3b751fa7b5fdb1d557de7e53a8674d9f3b98))
* **notifications:** with a mouse, point and press Clear instead of dragging ([e87956a](https://github.com/obuntu-os/obuntu/commit/e87956a092167844cabf48597260f8742d8c53d6))
* **phone:** security screen and Ask AI; fix the Android app crashing after 6 hours ([cdf30c0](https://github.com/obuntu-os/obuntu/commit/cdf30c0765a6f8e4bd5424491255fff062e0cf94))
* **pilot:** click grounding for vision clicks, logged per click (off by default) ([90a04d7](https://github.com/obuntu-os/obuntu/commit/90a04d7d2c6899681261ff970393e64c268b0b06))
* **pilot:** click grounding for vision clicks, logged per click (off by default) ([ffd3d29](https://github.com/obuntu-os/obuntu/commit/ffd3d29c2e82a8a25b542d4033f7b3e29cb3eb82))
* **pilot:** optional obuntu-inferd engine with fallback to llama-server ([82e9fb0](https://github.com/obuntu-os/obuntu/commit/82e9fb036fdb068ee32787ca1f171b3ce2e8e9f2))
* **pilot:** optional obuntu-inferd engine, with automatic fallback to llama-server ([78a95dd](https://github.com/obuntu-os/obuntu/commit/78a95dd70744e4a09530589ed570387fb939200f))
* **site:** every page in all three designs, and a proper phone menu ([fb9f36f](https://github.com/obuntu-os/obuntu/commit/fb9f36f4a076379fe7d0823b149a1d8af1dee370))
* **site:** every page in all three designs, and one menu that works on phones ([35556bd](https://github.com/obuntu-os/obuntu/commit/35556bd52f1caeb462709e4896724932ba6d8373))
* **site:** new design with three homepages, AI and Hyprland pages, share cards and search data ([e932774](https://github.com/obuntu-os/obuntu/commit/e932774f6ed05116647686047f027557e52f354f))
* **site:** new design, three homepages to compare, AI page and search work ([69fdf1e](https://github.com/obuntu-os/obuntu/commit/69fdf1eddd0c0092f58d3c6f1b39889b016b1e81))
* **site:** prove ownership to Google Search Console ([0fe392f](https://github.com/obuntu-os/obuntu/commit/0fe392f9b917b82a3452032304713ab11bff9c35))


### Bug Fixes

* **backports:** a package without Ubuntu patches can be built from a new release ([62ed437](https://github.com/obuntu-os/obuntu/commit/62ed4379822dcd2379bdeda0706a040f437814f6))
* **backports:** an unapproved publish no longer blocks later ones; approved ones are signed by themselves ([18abb8e](https://github.com/obuntu-os/obuntu/commit/18abb8e65656614fcd54ea679cea723d1553ebc5))
* **backports:** apt source finds every backport's source ([d2c5127](https://github.com/obuntu-os/obuntu/commit/d2c51279e8d1af5c49eeaa0d837826bb4304ae80))
* **backports:** keep the whole build log when a build fails ([222ef5f](https://github.com/obuntu-os/obuntu/commit/222ef5f7dbddf47d8b032eed1ae536e9005470a7))
* **cards:** a card closes when its question no longer matters, and never closes someone else's card ([b00b42e](https://github.com/obuntu-os/obuntu/commit/b00b42e47df1b9828b07ef269d8a61accb987edd))
* **ci:** files over 25 MiB no longer block every update from reaching obuntu.dev ([1f0629e](https://github.com/obuntu-os/obuntu/commit/1f0629ec33f2f3af2b1a4defb2f51d7aa87d5758))
* **computer:** Chromium page boxes on scaled displays ([4a80de5](https://github.com/obuntu-os/obuntu/commit/4a80de594ea8d4c1458096882436392a24d1d0b5))
* **computer:** Chromium page boxes on scaled displays (device px -&gt; logical) ([f9b61d7](https://github.com/obuntu-os/obuntu/commit/f9b61d7f044595f722a87350fc6164410f3ebb1b))
* **computer:** click check needs pixel evidence; per-turn timing log ([b33fb5d](https://github.com/obuntu-os/obuntu/commit/b33fb5dcf14aa2581aadd79067dc10540c76302d))
* **computer:** click check needs pixels or a strong signal; per-turn timing log ([39fa627](https://github.com/obuntu-os/obuntu/commit/39fa627a7d9974d8ec690a1117599c5e285956ad))
* **computer:** the window under the pointer notices it, so hover menus and hover buttons work ([288cd82](https://github.com/obuntu-os/obuntu/commit/288cd820fc1bc26bbfda44bb8066520c257a8007))
* **desktop:** faster window switching: Alt+Tab raises the window, no endless border animation, shorter animations ([409f67a](https://github.com/obuntu-os/obuntu/commit/409f67a0c496ab3cc0780c042ad5f6f3378e3d14))
* **desktop:** the window that gets the focus always comes to the front ([c5c6f8a](https://github.com/obuntu-os/obuntu/commit/c5c6f8ac654c1751b038f6f9a7ab87424dd2f481))
* **iso:** find every package the small ISO left files out of ([b124595](https://github.com/obuntu-os/obuntu/commit/b124595cc4d1b86b43e009c5020903d0dd4b7cfd))
* **iso:** netinstall verifier ([7736443](https://github.com/obuntu-os/obuntu/commit/7736443a45a5b820ca9297f05422c1a67a66e358))
* **iso:** no snaps without a desktop; required-file check can fail ([d32ae95](https://github.com/obuntu-os/obuntu/commit/d32ae95adb47fae06b85ffadcf5779bd1702508f))
* **llm:** build-engine works without CUDA, never replaces the stock llama-server ([#279](https://github.com/obuntu-os/obuntu/issues/279)) ([50e321e](https://github.com/obuntu-os/obuntu/commit/50e321ed07016519a654b2c64eabd25e2951f349))
* **mac-native:** call video, clean shutdown and faster messaging for Mac apps ([f0d8edf](https://github.com/obuntu-os/obuntu/commit/f0d8edf41215b998fe54bf830f046a353070e33b))
* **mac-native:** Teams call video, clean shutdown and faster messaging ([937402b](https://github.com/obuntu-os/obuntu/commit/937402b8c7815b85a6f07afa0b760683abcc4e2d))
* **mac-native:** windows that stayed black, and state left by closed layers ([6bf0807](https://github.com/obuntu-os/obuntu/commit/6bf0807a8da970b0f4b41884cadb9e1f34c5c1bf))
* **malware:** files over 25 MB are really read, and anything not fully read is said, not called OK ([441bd86](https://github.com/obuntu-os/obuntu/commit/441bd86be2da2383accdca10b6a6f056d50b6075))
* **malware:** Full mode scheduled scans weren't reading files; odd names can't stop or escape a scan ([3b12c5f](https://github.com/obuntu-os/obuntu/commit/3b12c5f05f8a15f1d86982ff499e974dae4be8bb))
* **malware:** give the scanner time to stop while it reloads its signatures ([431cc02](https://github.com/obuntu-os/obuntu/commit/431cc028db753fd8dafcaf65007caf733450cf85))
* **pilot:** a named retry target may sit up to 160 px from the model's point ([158cdcd](https://github.com/obuntu-os/obuntu/commit/158cdcd8ddd090cfa28e0182b89e10e4a562ab9a))
* **privacy:** also remove hwctl at the first start of a new install ([2c63641](https://github.com/obuntu-os/obuntu/commit/2c636418d6a1cbb5d9d718bb9fed13b700319022))
* **privacy:** hwctl stayed on new desktop installs ([23087bd](https://github.com/obuntu-os/obuntu/commit/23087bd027397047ac84fc55c1657f78beff44d8))
* **privacy:** remove hwctl on the real first start, and never save it as the owner's choice ([d9a8ed3](https://github.com/obuntu-os/obuntu/commit/d9a8ed3c7c52526e1de0a94d5f36506a531e70c1))
* **privacy:** remove Ubuntu's hwctl hardware-reporting snap ([f80f341](https://github.com/obuntu-os/obuntu/commit/f80f34111baf62652c9eecab7fa929333abb4e3a))
* **privacy:** remove Ubuntu's hwctl snap, which can send hardware details to Canonical ([0ea172d](https://github.com/obuntu-os/obuntu/commit/0ea172dad75782eeced012ea831589e2450749d7))
* **s1:** the resident daemon loads an updated model instead of silently keeping the old one ([#266](https://github.com/obuntu-os/obuntu/issues/266)) ([27f4b6a](https://github.com/obuntu-os/obuntu/commit/27f4b6a8fe3ce14d9b4a56b84696c76d0e519bda))
* **security:** fail2ban's bans did nothing without nftables ([48d6495](https://github.com/obuntu-os/obuntu/commit/48d6495082d465544496bba5183473b35afdcdd4))
* **security:** install nftables, so fail2ban's bans really block ([c1ca536](https://github.com/obuntu-os/obuntu/commit/c1ca5368b6517c370a931a28a2120bd9dc8f456a))
* **site:** download button pointed at GitHub, where the ISOs no longer are; show live ISO sizes ([3d4e478](https://github.com/obuntu-os/obuntu/commit/3d4e478b8824a5a1dcce3f1e1e090531817cc698))
* **site:** plain headings, download first, correct rollback note; fix README Try links ([b1f3e12](https://github.com/obuntu-os/obuntu/commit/b1f3e126952580c9f1d449f43372b1548d3e7e9f))
* **site:** plain headings, download first; fix README Try links and rollback note ([d82a9b7](https://github.com/obuntu-os/obuntu/commit/d82a9b76633adae26f8ffcba2495a0c4200dd520))
* **updates:** wait for another install instead of failing ([d02362d](https://github.com/obuntu-os/obuntu/commit/d02362de2d6b5580c744b98306cb32242a9b3ff2))


### Performance Improvements

* **llm:** Engram patch issues about 10 GPU dispatches per layer instead of 17 ([#277](https://github.com/obuntu-os/obuntu/issues/277)) ([899d63d](https://github.com/obuntu-os/obuntu/commit/899d63d47b56cfa69b88c0a5bc3d4aa163a78a5d))


### Documentation

* no-desktop edition tested in the VM; steadier package-list tests ([f168dc1](https://github.com/obuntu-os/obuntu/commit/f168dc145eb282f7d69eed0cb986c2812b3a420a))
* **site:** list the no-desktop images ([c74156c](https://github.com/obuntu-os/obuntu/commit/c74156c6cec61131630f7585c2ceeedd74ef24e1))
* **site:** right size for the small ISO ([e9cdf9d](https://github.com/obuntu-os/obuntu/commit/e9cdf9d8a10331409d0ea85f0384bd1e0de2aa23))
* small ISO tested in the VM ([724410e](https://github.com/obuntu-os/obuntu/commit/724410e6ef876e58c0c06276f0c4dc245028f0cc))

## [1.6.0](https://github.com/obuntu-os/obuntu/compare/v1.5.0...v1.6.0) (2026-12-22)


### Features

* **clipboard:** Super+V picks from history and pastes in place; fix the history window hanging after a copy ([46332c2](https://github.com/obuntu-os/obuntu/commit/46332c2e477b6f274488d0e90928fc23acf2f6c4))
* **clipboard:** Super+V picks from history and pastes where you're typing ([42822d3](https://github.com/obuntu-os/obuntu/commit/42822d3b02de6fa5781eddae4c7efa5f22b12431))
* **computer:** size the local pilot to the machine ([#165](https://github.com/obuntu-os/obuntu/issues/165)) ([9410802](https://github.com/obuntu-os/obuntu/commit/9410802e129350bf79d9d066d2eeb222d1f198c9))
* **iso:** install alongside Windows from the guided installer ([a48eb4f](https://github.com/obuntu-os/obuntu/commit/a48eb4fbf472ee9bc5cb1682968ae8d83da5c569))
* **iso:** install alongside Windows from the guided installer ([6619bf7](https://github.com/obuntu-os/obuntu/commit/6619bf766163a214fb4436d9a5739439ddbef227))
* **keep-awake:** don't lock the screen while a chosen app is open ([a71a91c](https://github.com/obuntu-os/obuntu/commit/a71a91c7077c3376e24237f93af550300087a367))
* **keep-awake:** don't lock the screen while a chosen app is open ([ed15be4](https://github.com/obuntu-os/obuntu/commit/ed15be4c53948df157dd091de21200fd853e8e08))
* **mac-native:** native macOS compatibility layer (obuntu-mac) ([d11175c](https://github.com/obuntu-os/obuntu/commit/d11175c5fed64a555b391657b9b4e61a044472e9))


### Bug Fixes

* **bar:** fewer, merged top bar items that never overlap the clock ([57183f0](https://github.com/obuntu-os/obuntu/commit/57183f0fe03d5c67a1534219230da7d99c12e7f6))
* **bar:** merge top bar items and never overlap the clock ([698d503](https://github.com/obuntu-os/obuntu/commit/698d503432748453e963ad84bf185677197c9276))
* **ci:** a wrong feature total no longer fails master; the site build puts it right ([b950b40](https://github.com/obuntu-os/obuntu/commit/b950b4070b7e149a15fbb9cefdd24ca4c93cd8dc))
* **ci:** a wrong feature total no longer fails master; the site build puts it right ([042bbe4](https://github.com/obuntu-os/obuntu/commit/042bbe4b875ef67f9ef1f6a3412ff0c03470f09d))
* **computer:** action schema in the actors' trained key order, only action required ([#180](https://github.com/obuntu-os/obuntu/issues/180)) ([9ee6be8](https://github.com/obuntu-os/obuntu/commit/9ee6be89430eea5052c2584add39976935c8fa0d))
* **computer:** make local pilot serve start again ([#154](https://github.com/obuntu-os/obuntu/issues/154)) ([a4f2e17](https://github.com/obuntu-os/obuntu/commit/a4f2e17ef1c14d7b4d0a60f443046cc9f1ac2d0a))
* **computer:** open_app understands settings, generic names and missing targets ([#173](https://github.com/obuntu-os/obuntu/issues/173)) ([a32fb2f](https://github.com/obuntu-os/obuntu/commit/a32fb2f623bdbea453fe6299f129f6819df7ce38))
* **dual-boot:** no offer to start an erased Windows; the welcome note is always visible ([32fda8c](https://github.com/obuntu-os/obuntu/commit/32fda8c428000f78aeeb5853c156355e5c3799b9))
* **installer:** a double-click on Next no longer starts the install ([7a06b9b](https://github.com/obuntu-os/obuntu/commit/7a06b9b8b36db9a856a77ee5d1916d141150bee7))
* **iso:** alongside install can use the free space; BitLocker, clock, os-prober and clearer erase warnings ([4a7a3a0](https://github.com/obuntu-os/obuntu/commit/4a7a3a0b9ee46e32caac7dd0ef1d52d06d28395c))
* **iso:** the graphical installer shows its icons ([4475d33](https://github.com/obuntu-os/obuntu/commit/4475d33ef5f760d0a62b4e0bb9512e2448281e86))
* **iso:** the graphical installer starts; /run is noexec on the live system ([7c7c47a](https://github.com/obuntu-os/obuntu/commit/7c7c47a9a4729276ed922d33f1f9516e2553c19d))
* **keys:** Super+L locks the screen; layout switch moves to Super+Shift+L ([7ae98da](https://github.com/obuntu-os/obuntu/commit/7ae98da21b88aebb1ef46338647239fb910cfc89))
* **keys:** Super+L locks the screen; layout switch moves to Super+Shift+L ([885c918](https://github.com/obuntu-os/obuntu/commit/885c9183ee17cdff568ea611c4dd60574842f453))
* **macnative:** crash reports survive app crash handlers and name the Mac image ([29a64aa](https://github.com/obuntu-os/obuntu/commit/29a64aa7d773c3fd1ef63f0483f3881f44644369))
* **macnative:** one Mach broker per Mac app; tests never use the live broker ([be56d95](https://github.com/obuntu-os/obuntu/commit/be56d95fdc6b224a5acc97a00fd65bfc9b7b0374))
* **macnative:** raise open-file limit per Mac process, whole-number backing scale, package types from app declarations ([10b3b5d](https://github.com/obuntu-os/obuntu/commit/10b3b5dace63e53d1a464676f6ba6150a6bc5d28))
* **macnative:** remote CALayer trees render at the host's backing scale; honest stop alerts ([77c83d6](https://github.com/obuntu-os/obuntu/commit/77c83d6fcbfd75d02245ba6f09968bb9e98e998e))
* **perf:** name apps that share a launcher program by their arguments ([3ca3c8a](https://github.com/obuntu-os/obuntu/commit/3ca3c8ae0989759a5f8e2889544a7a1e5ed34dd7))
* **perf:** name apps that share a launcher program by their arguments ([08f2ca6](https://github.com/obuntu-os/obuntu/commit/08f2ca64e239649c158e6aae766c080c24a0e69d))
* **perf:** name macOS app bundles by their Info.plist, never show inline code as an app ([990a4ee](https://github.com/obuntu-os/obuntu/commit/990a4eef6b5ce237c3dbfe84a508c90d40070414))
* **pilot:** show "Your turn" however fast the person answers; the required check fails when tests fail ([d8a2a39](https://github.com/obuntu-os/obuntu/commit/d8a2a391198eab64c0c36efea22cb45944c61088))
* **pilot:** zoom into the full-resolution capture, so GroundCascade actually runs ([db5a5a4](https://github.com/obuntu-os/obuntu/commit/db5a5a415a110377c289273e7d92a1f8c107c172))
* **pilot:** zoom into the full-resolution capture, so GroundCascade actually runs ([a061076](https://github.com/obuntu-os/obuntu/commit/a0610764a19ccc09bb1d741cd11fd831e3025df0))
* **security-center:** a ready Obuntu backport installs itself; no contradictory headline or duplicate Fix button ([512d65a](https://github.com/obuntu-os/obuntu/commit/512d65a39af6bec69b2b4ec9087faca9ac3e2b19))


### Performance Improvements

* **phone:** stop using most of a CPU core while a phone is connected ([5a4b24a](https://github.com/obuntu-os/obuntu/commit/5a4b24a3556b78aecdc5c08be3795c55f76315e0))
* **phone:** stop using most of a CPU core while a phone is connected ([2bdcf37](https://github.com/obuntu-os/obuntu/commit/2bdcf375ddcc34e6359cde1e27b421cc5196402e))
* **screen:** read detected boxes side by side, decode the screenshot once ([13b2af6](https://github.com/obuntu-os/obuntu/commit/13b2af63f813d5e5d52ed370e4dde042f060799a))
* **screen:** read detected boxes side by side, decode the screenshot once ([997eb31](https://github.com/obuntu-os/obuntu/commit/997eb319563e2aa980b2b6c8882371c2788eb5f6))
* **screen:** take the detector's thread count from its model card ([cf84460](https://github.com/obuntu-os/obuntu/commit/cf8446024187e64b692bd7bf99cb7f14f75bf1b9))
* **screen:** take the detector's thread count from its model card ([f938e73](https://github.com/obuntu-os/obuntu/commit/f938e736a7432429f954090d4e991bd5c524ced9))


### Security

* quiet until something needs you or a restart is due ([9965c99](https://github.com/obuntu-os/obuntu/commit/9965c99767263f2e29d054c58ad391bc4272af16))


### Documentation

* bring the generated status pages back in step ([453510c](https://github.com/obuntu-os/obuntu/commit/453510c908bfce1a7f6cbdfbeaeb4a9da799295f))
* bring the generated status pages back in step ([60f84e5](https://github.com/obuntu-os/obuntu/commit/60f84e5d14e2f4de4f1e6c3f107d363bec8b3c5e))
* what install alongside has been tested with ([655b3ab](https://github.com/obuntu-os/obuntu/commit/655b3abf58dba246c76ee0becb438522e24ad979))

## [1.5.0](https://github.com/obuntu-os/obuntu/compare/v1.4.0...v1.5.0) (2026-12-18)


### Features

* **window:** Freedom mode magnetic edge/corner snap (SnapOverlay) & Aero Shake ([659585e](https://github.com/obuntu-os/obuntu/commit/659585e73026066f4cb0a9708368aed0f662004c))


### Bug Fixes

* **capture:** native Quickshell CaptureOverlay region picker & zero accidental drag cancels ([c5a634a](https://github.com/obuntu-os/obuntu/commit/c5a634ac8875fe2b6bcc471b996ad6f6dee7896f))
* **freedom:** eliminate maximize click-through, reserve hyprbars height on snap, and persist gestures service ([#149](https://github.com/obuntu-os/obuntu/issues/149)) ([a82f186](https://github.com/obuntu-os/obuntu/commit/a82f186c51759d431be211bc4df71d4c7b2b99a4))

## [1.4.0](https://github.com/obuntu-os/obuntu/compare/v1.3.0...v1.4.0) (2026-12-18)


### Features

* **agent-layer:** live Hyprland + AT-SPI2 event-driven VM proof (35/35), fixes & measurements ([5de1b4f](https://github.com/obuntu-os/obuntu/commit/5de1b4f472c951679e9a6d0c09a7b5fd1f977047))
* **ai:** T3 Chat-style AI Threads UI (left/right alignment, Markdown & safe HTML rendering) ([b65d679](https://github.com/obuntu-os/obuntu/commit/b65d679ba9dd4fcb02f4ed06871c0ecb4605e3fe))
* **android:** add optional native Android APK app support via Waydroid + multi-window + Flea ([65f6f7b](https://github.com/obuntu-os/obuntu/commit/65f6f7be421b3dab5378d360a00a41538a0d6fc7))
* **clipboard:** add CE+ privacy shield, offline OCR scanning, ephemeral TTL, and RAM-only Taildrop inbox ([00c94dc](https://github.com/obuntu-os/obuntu/commit/00c94dc4e4f4487842e442307ec73f6a7b85f0fa))
* **clipboard:** add native Quickshell clipboard overlay and safe Taildrop sharing ([42900dc](https://github.com/obuntu-os/obuntu/commit/42900dceabb1151f49e14c41a01d81fdffc49472))
* **clipboard:** add native Quickshell clipboard overlay and safe Taildrop sharing ([23562b6](https://github.com/obuntu-os/obuntu/commit/23562b6cb569a887a484ec307aa73e710c2b19de))
* **computer:** add Co-Pilot mouse-free MCP mode and unmistakable active HUD ([d896c6e](https://github.com/obuntu-os/obuntu/commit/d896c6e7059d5df5801af3bb004ad4e84fa055eb))
* **computer:** block cloud AI screenshots when Teams or sensitive apps are visible ([77806ac](https://github.com/obuntu-os/obuntu/commit/77806ac096cff3c5827f22454a393685857ad196))
* **computer:** Co-Pilot mouse-free MCP mode, deliberate Pilot takeover & unmistakable active HUD ([9c7f001](https://github.com/obuntu-os/obuntu/commit/9c7f0015585c7c361da4d3c4eec55fc2096c1aeb))
* **computer:** integrate local obuntu-model-vision and obuntu-model-pilot ([5472bf2](https://github.com/obuntu-os/obuntu/commit/5472bf2da233ec9120015e50d79985c828910742))
* **desktop:** add Freedom, Stacked, Tiling & Master window layouts with overlay-first UX ([ad4e17d](https://github.com/obuntu-os/obuntu/commit/ad4e17d19cf72ccbc54147ed8b700b13009160f3))
* **desktop:** add native Android APK app support via Waydroid and binderfs ([c552db1](https://github.com/obuntu-os/obuntu/commit/c552db1fc50486a4978dd69dcb4bf916c0580fa7))
* **desktop:** add native Obuntu Exposé & Mission Control with Hot Corners ([936b712](https://github.com/obuntu-os/obuntu/commit/936b712725936ce272c8fe4e40837d1fbf20277c))
* **desktop:** add native Obuntu Exposé & Mission Control with Hot Corners ([d27fb28](https://github.com/obuntu-os/obuntu/commit/d27fb28389f5ac50e23c20e41bcdf8e06d0fcac4))
* **desktop:** add smart obuntu-open file opener with terminal fallback and app recommendations ([24eda18](https://github.com/obuntu-os/obuntu/commit/24eda183167869b4b8a8e4fdbda7831fc7377cdc))
* **desktop:** add smart obuntu-open file opener with terminal fallback and app recommendations ([7be6a99](https://github.com/obuntu-os/obuntu/commit/7be6a997da8cc3e92c8bfbdb80d4d2342b664f27))
* **dock,launcher:** SpaceDock high-contrast defaults, dock 9-dot App Grid button, visual Apps launcher ([2e22d0f](https://github.com/obuntu-os/obuntu/commit/2e22d0f1766c8bada58542248ef6c55bfd57dde0))
* **dock,launcher:** SpaceDock high-contrast defaults, dock 9-dot App Grid button, visual Apps launcher ([6f118d2](https://github.com/obuntu-os/obuntu/commit/6f118d28dce694f68ba916f5a8b2394109cc3442))
* **dock:** add optional priard/spacedock support with live per-app window previews ([e4f55b3](https://github.com/obuntu-os/obuntu/commit/e4f55b37e44acafccb3c57e0f0bee0efb6988a3e))
* **dock:** add optional priard/spacedock support with live per-app window previews ([41eb7d2](https://github.com/obuntu-os/obuntu/commit/41eb7d24db403e611baf469dfc622fcd881d693d))
* **doctor:** add dracut-shutdown/finalrd fix rules and scope/timeout noise hygiene ([3dce03b](https://github.com/obuntu-os/obuntu/commit/3dce03bd75bae7f95139c5f2397b0f7164214b80))
* **doctor:** add dracut-shutdown/finalrd fix rules and suppress transient scope/timeout noise ([e8dbff0](https://github.com/obuntu-os/obuntu/commit/e8dbff0eb6831ccc11bfa8cce64c1b9c375b76ac))
* **doctor:** native Rust obuntu-doctor as a multi-arch APT package ([9bbc9b6](https://github.com/obuntu-os/obuntu/commit/9bbc9b69546506c75519ec9390719339b06a754f))
* **doctor:** native Rust obuntu-doctor crate and multi-arch APT package ([f6fbd1a](https://github.com/obuntu-os/obuntu/commit/f6fbd1a731566de713ba26cdb27bd107ab15ccff))
* **enterprise:** remember directory last user in greeter, wire managed phone policy & verify hypridle lock ([3f13a2f](https://github.com/obuntu-os/obuntu/commit/3f13a2f77801d64a2e5cc510cea5d7ccf3818eca))
* **flea:** migrate default file manager to Flea with SMB/Tailscale and installer swap ([28067bc](https://github.com/obuntu-os/obuntu/commit/28067bc2960c8eb8fc1b9e0955fe9a59dbc4d31c))
* **flea:** migrate default file manager to Flea with SMB/Tailscale and installer swap ([10e842a](https://github.com/obuntu-os/obuntu/commit/10e842afd80c5a793aa35eb9b1935c2ce3b7fff7))
* **flea:** package obuntu-flea multi-arch APT deb and xdg-terminal-exec shim ([1202bc7](https://github.com/obuntu-os/obuntu/commit/1202bc7a4643e7e0956c9ff5ac6746708123012d))
* **flea:** package obuntu-flea multi-arch APT deb and xdg-terminal-exec shim ([c8b8c79](https://github.com/obuntu-os/obuntu/commit/c8b8c79f33614676c3cc7356f63171521e9fb1ec))
* implement ADMX/LAPS/local vision & pilot models, fix VM E2E bugs, verify 126 features ([c7bf552](https://github.com/obuntu-os/obuntu/commit/c7bf552078a976182542abf262eeafcae60d62fb))
* **installer:** add graphical installer & setup customizer GUI and split optional obuntu-phone package ([96b6a95](https://github.com/obuntu-os/obuntu/commit/96b6a958b2b29de0990211e6ddad399240aff791))
* **installer:** add native Wayland graphical installer & customizer GUI and split optional obuntu-phone package ([a1a443a](https://github.com/obuntu-os/obuntu/commit/a1a443a5996d418fc4ff6a3067ef3161622716f1))
* **installer:** make file manager optional (none) with Flea recommended ([e4a07be](https://github.com/obuntu-os/obuntu/commit/e4a07be1ace073dc82386e581d3d71904d25fd41))
* **iso:** boot native Wayland graphical setup wizard directly in live ISO ([063c310](https://github.com/obuntu-os/obuntu/commit/063c310cc56b175e5830784791484462f4075f79))
* **iso:** boot native Wayland graphical setup wizard directly in live ISO ([2fb3dc6](https://github.com/obuntu-os/obuntu/commit/2fb3dc61327528e8a8b463d2e2438486a299a9c9))
* **launcher:** upgrade Super+Space into Unified Spotlight + Grouped Command Palette ([8a30fec](https://github.com/obuntu-os/obuntu/commit/8a30fec74855004bfc954a70e13f4c349089ee31))
* **launcher:** upgrade Super+Space into Unified Spotlight + Grouped Command Palette ([76599c8](https://github.com/obuntu-os/obuntu/commit/76599c8b59093628f7ede6f4571aedb63b9826a7))
* **memory:** add real memory accounting and local AI model headroom ([9866953](https://github.com/obuntu-os/obuntu/commit/98669536019a9d2d8a874d13a4830edfdcd00c3d))
* **memory:** real memory accounting and local AI model headroom ([b4a319c](https://github.com/obuntu-os/obuntu/commit/b4a319c8050f23788fbf03d6e371c863abee2a05))
* **menu:** group multi-mode menu items with inline choice pills ([7d044ed](https://github.com/obuntu-os/obuntu/commit/7d044edc45f3e5384a370ce4849201395c4a3947))
* **menu:** group multi-mode menu items with inline choice pills ([6073636](https://github.com/obuntu-os/obuntu/commit/6073636b0f3457dce76483523ca210e76b82f7f5))
* **mobile:** add Android APK & iOS IPA CI build workflow and fix mobile build readiness ([9b6506f](https://github.com/obuntu-os/obuntu/commit/9b6506f19c05bfd66712f6fcc05457291da77c34))
* **phone:** add Android screen control / DeX virtual desktop and iOS AirPlay mirroring ([1980b9a](https://github.com/obuntu-os/obuntu/commit/1980b9aaf68143c09259bb6a4e045e148b2945c3))
* **phone:** add Android screen control, DeX desktop mode, and iOS AirPlay mirroring ([2dbef94](https://github.com/obuntu-os/obuntu/commit/2dbef94752a1cd1accc291ba788e55339ff9c25b))
* **phone:** add native Android/iOS companion apps and real-time /api/events SSE push stream ([87d69ad](https://github.com/obuntu-os/obuntu/commit/87d69adee8c48fe96974adf26ef895c79d7231b3))
* **phone:** add native Android/iOS companion apps and real-time SSE push stream ([8c2a822](https://github.com/obuntu-os/obuntu/commit/8c2a822c3c4f95f3c9b27a7e1cb6fd423a46b866))
* **phone:** live polkitd/PAM/USB VM proof (74/74), D-Bus signature fix & AppArmor profile ([8b01b3f](https://github.com/obuntu-os/obuntu/commit/8b01b3f1326b97d6bb4203a99bd3744717a73262))
* **pkg:** add multi-package batch install and apt-get -s pre-flight preview ([921fc04](https://github.com/obuntu-os/obuntu/commit/921fc0433c59f5e1e8e3226d0fba129bb9452b00))
* **pkg:** add multi-package batch install and apt-get -s pre-flight preview ([447fa0f](https://github.com/obuntu-os/obuntu/commit/447fa0f6de9667dd9353fc20bca0939490cf7f04))
* **power:** add dynamic CPU boost thermal target to obuntu-cooling daemon ([7a62ee9](https://github.com/obuntu-os/obuntu/commit/7a62ee989c411f4f90116d0dfbc21c81f1a7bfc7))
* **power:** add dynamic CPU boost thermal target to obuntu-cooling daemon ([8ef3a85](https://github.com/obuntu-os/obuntu/commit/8ef3a857e02f1559ff221af542d3a71c87d71c87))
* **power:** display active CPU boost thermal cap in Power panel ([e190ad7](https://github.com/obuntu-os/obuntu/commit/e190ad7d8671657f46710de20cfead8598132bf6))
* **power:** display active CPU boost thermal cap in Power panel ([05f5fd4](https://github.com/obuntu-os/obuntu/commit/05f5fd4ffd2f18ebe8163802e3bb886da1aefa86))
* **quickshell:** redesign Pilot and Voice panels for everyday accessibility ([9539feb](https://github.com/obuntu-os/obuntu/commit/9539feb3d6cb5e140ee314f412e8914a03fe821e))
* **security:** add LUKS2 PQ audit, ML-KEM WireGuard PSK exchange, and Rosenpass helper ([da2ff0b](https://github.com/obuntu-os/obuntu/commit/da2ff0b6d31a311eff99b822794710c82b2bf66d))
* **security:** add one-click Fix all security issues button and obuntu-security fix-all ([37c629a](https://github.com/obuntu-os/obuntu/commit/37c629a69b4f862076cece9325561be79ca8b92b))
* **security:** add one-click Fix all security issues button and obuntu-security fix-all ([bde0cdb](https://github.com/obuntu-os/obuntu/commit/bde0cdb243dc50a14cbe6cacc7ba3758fe847ab2))
* **security:** add Post-Quantum Cryptography (PQC) & Kernel 7.0 hardening pack ([7a0b3d9](https://github.com/obuntu-os/obuntu/commit/7a0b3d98420ea18934776dfcdf6f7ba961e7c9a4))
* **security:** add Post-Quantum Cryptography (PQC) & Kernel 7.0 hardening pack ([493103a](https://github.com/obuntu-os/obuntu/commit/493103a99da2c715ed04c4567d0a39874ccce673))
* **security:** Post-Quantum LUKS2 audit, ML-KEM WireGuard PSK exchange & Rosenpass helper ([6a1b677](https://github.com/obuntu-os/obuntu/commit/6a1b6777ecab1e6a90f3f8dab0749f33407cb5b1))
* **spacedock:** add Light/Dark themes, installer integration & preview parity ([81955d9](https://github.com/obuntu-os/obuntu/commit/81955d99b3cef3f0420a7c74085419abe5ea0d89))
* **spacedock:** add Light/Dark themes, installer integration & preview parity ([e3e0a08](https://github.com/obuntu-os/obuntu/commit/e3e0a08d2681529e92f864342514a97de61bedde))
* **spacedock:** upgrade pin to v0.13.2 with SHA-256 verification and upstream-sync ([e6b1f02](https://github.com/obuntu-os/obuntu/commit/e6b1f020c586cfcf7224c9b02e51b0b63dd9a7cf))
* **spacedock:** upgrade pin to v0.13.2 with SHA-256 verification and upstream-sync ([37d5b49](https://github.com/obuntu-os/obuntu/commit/37d5b493c37e95b92c5a285f3f6642b9e5937315))
* **voice:** standalone CPU personal voice tuning, recorder fallbacks, and obuntu-voice-profiles launcher ([e970f59](https://github.com/obuntu-os/obuntu/commit/e970f594550a5b112e2ff7b944acd9073663b0e6))
* **windows:** add Freedom, Stacked, Tiling & Master layouts with overlay-first UX ([814c1e1](https://github.com/obuntu-os/obuntu/commit/814c1e15b9f72692ea02f89b1372c0650d9dd34e))


### Bug Fixes

* **android:** ignore compile-only errorprone annotations referenced by Tink in R8 ([292e241](https://github.com/obuntu-os/obuntu/commit/292e2410e1d975c8f1c641b2e0dc4d65d35119b4))
* **apt:** preserve downloaded companion .debs in build-obuntu-debs.sh ([fd9d83e](https://github.com/obuntu-os/obuntu/commit/fd9d83ee31a54c7befc1fb3b865daa1a989bd096))
* **apt:** preserve downloaded companion .debs in build-obuntu-debs.sh ([2b1f4f2](https://github.com/obuntu-os/obuntu/commit/2b1f4f2d6bafd31170df7827638a72809107e076))
* **boot:** depend on cpio so dracut-shutdown unpacks initrd cleanly on Ubuntu 26.04 ([915f52b](https://github.com/obuntu-os/obuntu/commit/915f52b061b851c50c7f991dc67a8e95f41d5818))
* **boot:** depend on cpio so dracut-shutdown unpacks initrd cleanly on Ubuntu 26.04 ([551369a](https://github.com/obuntu-os/obuntu/commit/551369a6fb31259e7d4a8bb24ef268b32518dd9e))
* **cli:** prioritize sibling overlay lib ahead of /usr/local/lib/obuntu ([f749602](https://github.com/obuntu-os/obuntu/commit/f7496024650c299ea4ea7081775eba2f667bed5a))
* **cooling:** wake obuntu-cooling daemon immediately on SIGTERM/SIGINT ([1d78ead](https://github.com/obuntu-os/obuntu/commit/1d78ead2f7c2bde078762751d37fb40f781b6429))
* **cooling:** wake obuntu-cooling daemon immediately on SIGTERM/SIGINT ([128587f](https://github.com/obuntu-os/obuntu/commit/128587f5c76916f9717e00f7dc08b5be1e271dce))
* **copy-paste,install:** migrate existing foot.ini clipboard keys and set --force-confold in obuntu-customize ([946b412](https://github.com/obuntu-os/obuntu/commit/946b412e987c724a603386ca8663cc502252b7e2))
* **copy-paste:** also migrate existing Ghostty config for Super+C/Super+V clipboard bindings ([ebeba51](https://github.com/obuntu-os/obuntu/commit/ebeba51c14312f56ccce5c7822d2e1784534702c))
* desktop shell, GUI panels, voice dictation, packaging (rebased [#10](https://github.com/obuntu-os/obuntu/issues/10)) ([2bde527](https://github.com/obuntu-os/obuntu/commit/2bde527684f0c356ec2d969ebb6127edebc66d4f))
* **desktop:** prevent double titlebars and make screenshots RAM-only by default ([35cc752](https://github.com/obuntu-os/obuntu/commit/35cc752f0d2b941391b11009232d50234cba7c61))
* **desktop:** prevent double titlebars and make screenshots RAM-only by default ([2ab38ca](https://github.com/obuntu-os/obuntu/commit/2ab38ca6aa6016e1de1d46bd8fa3da3fff056626))
* **desktop:** route brightness/kbd sliders via logind and align TopBar center/right items ([2ba8b1f](https://github.com/obuntu-os/obuntu/commit/2ba8b1f8e3abcbdf48334212409a57fa22f2f3c2))
* **desktop:** route Super+Space menu actions to native Quickshell UI ([c1f08d5](https://github.com/obuntu-os/obuntu/commit/c1f08d557bc9c1d7db00c7536de2cd424889a1d3))
* **desktop:** route Super+Space menu actions to native Quickshell UI ([3ab40e2](https://github.com/obuntu-os/obuntu/commit/3ab40e2ec8ccb6272ab65c89bfe5ed093e59cc95))
* **directory:** set restrict anonymous = 1 so realm join can read the domain SID ([1e8f4c8](https://github.com/obuntu-os/obuntu/commit/1e8f4c80bd9f251c990865aa9407c1a5b5b7aa70))
* **directory:** wait for Samba sign-ins, delegate Obuntu Joiners, and fix SSSD offline PAM caching ([a37d420](https://github.com/obuntu-os/obuntu/commit/a37d420934979dcae3edbd89fdc43743bf76ba9b))
* **directory:** wait for Samba sign-ins, delegate Obuntu Joiners, and fix SSSD offline PAM caching ([6e6ec3e](https://github.com/obuntu-os/obuntu/commit/6e6ec3ee71bbbee9569d4bcbdcc91ba37b63ca00))
* **dock:** render right-click menu as PanelWindow layer instead of xdg PopupWindow ([f2221b0](https://github.com/obuntu-os/obuntu/commit/f2221b0c01bdcd61e30eb9e4c98bcc9433161721))
* **dock:** reposition window preview on icon change and match appIds case-insensitively ([51244b0](https://github.com/obuntu-os/obuntu/commit/51244b02ca39ebedc741043064859d6d33b5cdd7))
* **doctor:** dispatch push hooks for task and notification events ([ec5f151](https://github.com/obuntu-os/obuntu/commit/ec5f15158a9525a523065d598a923363c8810e41))
* **doctor:** dispatch push hooks for task and notification events ([93130cb](https://github.com/obuntu-os/obuntu/commit/93130cb8e173aeaecdb5af1ec4026157172e6e38))
* harden launcher search ranking, user-data preservation on remove, and lock-screen menu guard ([03c203c](https://github.com/obuntu-os/obuntu/commit/03c203c71a4fa08efb9dd732dc93df3d75959259))
* harden launcher search ranking, user-data preservation on remove, and lock-screen menu guard ([fb495b3](https://github.com/obuntu-os/obuntu/commit/fb495b3463763d837498929323fd71a6e43de015))
* headphone OSD/audio port switcher, 64G+ app.slice cap, Wi-Fi autoconnect ([d775465](https://github.com/obuntu-os/obuntu/commit/d7754654295bce8371fe2308828393485bfa0873))
* headphone OSD/audio port switcher, 64G+ app.slice cap, Wi-Fi autoconnect ([a2a7f08](https://github.com/obuntu-os/obuntu/commit/a2a7f08f1e43949c12615b83aeabe30edef8c246))
* **install:** guard same-dir --local-repo in obuntu-customize and define apt_update in obuntu-finish-install ([1869a49](https://github.com/obuntu-os/obuntu/commit/1869a49bfcb8d831d980a685e3c3c1c6efe18716))
* **io:** leave NVMe on kernel default scheduler and use kyber on non-rotational SATA/MMC/virtio disks ([afa791e](https://github.com/obuntu-os/obuntu/commit/afa791e705405c95833993684234e111c75122bf))
* **io:** leave NVMe on kernel default scheduler and use kyber on non-rotational SATA/MMC/virtio disks ([8ccddf1](https://github.com/obuntu-os/obuntu/commit/8ccddf149198fa47e5fe239170bf76e637e56160))
* **launcher:** All apps grid sizing and Assign keyboard shortcut key-capture mode ([54a8e85](https://github.com/obuntu-os/obuntu/commit/54a8e855c4005d7f3a8dd42a609e2b333724e208))
* **malware:** fall back to sudo when pkexec is absent instead of crashing with FileNotFoundError ([da1974e](https://github.com/obuntu-os/obuntu/commit/da1974e7a71d362c3bf4abfc45798eb90d6cda01))
* **mcp:** pre-check cloud privacy guard before screenshot capture and add MCP guard tests ([41b325f](https://github.com/obuntu-os/obuntu/commit/41b325f95b207e3c9f296134f990736956c9338e))
* **mcp:** pre-check cloud privacy guard before screenshot capture and add MCP guard tests ([fb4f7bf](https://github.com/obuntu-os/obuntu/commit/fb4f7bf78ebda180cee98ea0015484f255ff96e7))
* **memory:** add &lt;=16 GiB full-RAM zstd zram profile and stop live zram0 restarts ([ea527ca](https://github.com/obuntu-os/obuntu/commit/ea527ca072e22a89dc08c9c78d2755d81e1f6f0a))
* **memory:** add &lt;=16 GiB full-RAM zstd zram profile and stop live zram0 restarts ([9a11073](https://github.com/obuntu-os/obuntu/commit/9a11073551f9fac8198d57af7da1935fcbe131e1))
* **obuntu-doctor:** bound async hook threads and avoid thread-spawn panics ([e2c1672](https://github.com/obuntu-os/obuntu/commit/e2c1672d9a234c714591c31d227494c66b394ebf))
* **obuntu-doctor:** bound async hook threads and avoid thread-spawn panics ([35e7d00](https://github.com/obuntu-os/obuntu/commit/35e7d0095df982f7d67e7406a0ad3fcf113ab257))
* **obuntu-doctor:** make async_hook_burst non-blocking test deterministic under slow overlayfs ([b3735a2](https://github.com/obuntu-os/obuntu/commit/b3735a2a974d948a232135b23a1ed6e4bedb0ef7))
* **obuntu-doctor:** make async_hook_burst non-blocking test deterministic under slow overlayfs ([24cd849](https://github.com/obuntu-os/obuntu/commit/24cd84942c03107d3bf1b6c39c3511c56a356708))
* options menu gets Up/Down/Enter first; voice daemon no longer deletes a newer daemon's socket ([e299638](https://github.com/obuntu-os/obuntu/commit/e299638660331a0ec2a0401dab2e5ab3a86ee3e8))
* **packaging:** declare Breaks/Replaces on older obuntu-ai for obuntu-phone ([774ba69](https://github.com/obuntu-os/obuntu/commit/774ba6959373590e023ff4ea6f603a0cacfd7c9d))
* **power:** break obuntu-cooling.service systemd ordering cycle with power-profiles-daemon ([8eafaca](https://github.com/obuntu-os/obuntu/commit/8eafaca9564a83ce3c0c12454d77df5e1fa834d9))
* **power:** break obuntu-cooling.service systemd ordering cycle with power-profiles-daemon ([9b298b7](https://github.com/obuntu-os/obuntu/commit/9b298b7d0f064243231b0b323c9f8177a0cfaf5f))
* **security:** bound malware scan memory and tolerate transient vanished files ([9668ab9](https://github.com/obuntu-os/obuntu/commit/9668ab953035156cf7ecbba26dc6bf2c1ea16318))
* **security:** handle vanished files gracefully in obuntu-malware-scan & bound RAM/scope ([2a64b1f](https://github.com/obuntu-os/obuntu/commit/2a64b1fb433e8667479341c11c4bd98d44fa54a9))
* **site:** add root-styled 404.html to prevent broken Pages SPA fallback ([#51](https://github.com/obuntu-os/obuntu/issues/51)) ([43a537a](https://github.com/obuntu-os/obuntu/commit/43a537a630f08e252a0cc23445a86615f58c98d8))
* **site:** restore high-contrast lime background and full-width span on mobile drawer Try live CTA ([9f87cd0](https://github.com/obuntu-os/obuntu/commit/9f87cd06b4f22ff8263661459243d7559debc1b6))
* **site:** restore high-contrast lime background and full-width span on mobile drawer Try live CTA ([125cc54](https://github.com/obuntu-os/obuntu/commit/125cc5471f94b9e861a7a9cb54388fb23e0673d3))
* **site:** restore mobile responsiveness across all pages and fix /desktop/ shortcut filter ([688fd49](https://github.com/obuntu-os/obuntu/commit/688fd49d9e67020cdfa5ff70f0ce93b9d08eb060))
* Super+V pastes into terminals, install pulseaudio-utils, make catalog test hardware-independent ([1c569f2](https://github.com/obuntu-os/obuntu/commit/1c569f286f1f78794b083bf13ee89501cdb816e2))
* **systemd:** bound systemd-coredump size and disk usage ([691e26a](https://github.com/obuntu-os/obuntu/commit/691e26a771b8b18189b54bdacc4ae51bbc8130de))
* **systemd:** bound systemd-coredump size and disk usage ([9d53aa0](https://github.com/obuntu-os/obuntu/commit/9d53aa003bfe6136e4244904628fdaa9240afc13))
* **tests:** eliminate obuntu-doctor async hook burst race and nightlight dash exec flake ([e1592db](https://github.com/obuntu-os/obuntu/commit/e1592db49b8c58cc0d96f7a83a9b61d4259446a4))
* **tests:** wait for Your turn caption before handback in pilot_loop_tests ([deafd89](https://github.com/obuntu-os/obuntu/commit/deafd89ecb9f6cc217ddbe1188134cebf024b394))
* **topbar:** align AI assistant star glyph and active count ([19eaac8](https://github.com/obuntu-os/obuntu/commit/19eaac838d11802167a639d9b28ad9131c1c598e))
* **topbar:** align AI assistant star glyph and active count ([70ae7d3](https://github.com/obuntu-os/obuntu/commit/70ae7d302c4d3ed0e36ca918d0d8840c53b57543))
* **topbar:** dynamic shrinking battery icon and low-battery warnings ([73e9aed](https://github.com/obuntu-os/obuntu/commit/73e9aedc400c33ca928d3362cb463021ad2a7731))
* **topbar:** dynamic shrinking battery icon and low-battery warnings ([57dd8be](https://github.com/obuntu-os/obuntu/commit/57dd8beca58450477a0874f7e3111c0c60187619))
* universal copy/paste binds and tdb-tools for directory backup ([26d7a92](https://github.com/obuntu-os/obuntu/commit/26d7a9217faef75010d046f21701d4d7feff4aef))
* **vm-e2e:** Doctor crash fallback, Launcher Esc/recent watch, Directory smbd/ufw/smb.conf, and Phone 2FA e2e ([4c4cd0b](https://github.com/obuntu-os/obuntu/commit/4c4cd0b2335be201748dfaaed90f0d35d65b6907))
* **vm:** dismiss mako toasts and close window process group in site_demo_shots.py ([55d805f](https://github.com/obuntu-os/obuntu/commit/55d805f3621b6c7743eb0c16467c0ada9e4a6266))
* **vm:** dismiss mako toasts and close window process group in site_demo_shots.py ([f7ea980](https://github.com/obuntu-os/obuntu/commit/f7ea9804eeb07ae9d242eaf45cc898ee80c1d63f))
* **vm:** wait for session, hold vm_lock, and sync overlay in site_shots.py ([9b3f5d4](https://github.com/obuntu-os/obuntu/commit/9b3f5d428aede55bb5452272f182fc69e649e5fd))
* **vm:** wait for session, hold vm_lock, and sync overlay in site_shots.py ([a55a447](https://github.com/obuntu-os/obuntu/commit/a55a447c9bcf37cac62b6e3a280b9fc52ec7e863))
* **voice:** support installed-system paths in obuntu-voice self-test ([3d707be](https://github.com/obuntu-os/obuntu/commit/3d707be06a00788fb3e12d8e17b33dbd10e5d322))
* **voice:** support installed-system paths in obuntu-voice self-test ([33160c7](https://github.com/obuntu-os/obuntu/commit/33160c7ae03492276c593eb64bbf5c20c20c657d))
* **vpn:** mark xl2tpd SIGTERM exit as clean shutdown ([bfcda2c](https://github.com/obuntu-os/obuntu/commit/bfcda2c94dd5b939026fd282ea05ba4b2c2ecb42))
* **vpn:** mark xl2tpd SIGTERM exit as clean shutdown ([312c23d](https://github.com/obuntu-os/obuntu/commit/312c23db2207515d49e9f657749f4091289ed3e6))
* Wave 2-4 bug fixes (context menu, voice socket, Foot/Ghostty Super+C/V, pactl, malware fallback, offline finish-install, customize, tdb-tools) & Precision 7680 verified status (230/232 Tested) ([c0780aa](https://github.com/obuntu-os/obuntu/commit/c0780aa1124191d599ec87d32c32138213a33899))


### Performance Improvements

* add SSD/I/O, tiered memory/ZRAM/OOM, desktop, and CE+ kernel tuning ([c4ed6c7](https://github.com/obuntu-os/obuntu/commit/c4ed6c7bc72be861d17854d4927993a661497b55))
* add SSD/I/O, tiered memory/ZRAM/OOM, desktop, and CE+ kernel tuning ([5959e2b](https://github.com/obuntu-os/obuntu/commit/5959e2bfd58fbe833c088cb87ec62ac3edd97177))
* **security:** honor CACHEDIR.TAG (outside Downloads/tmp) and skip Bun/T3/uv caches ([7422e73](https://github.com/obuntu-os/obuntu/commit/7422e737699a7dcb5d4d7845ad1d1ed2d7caa286))
* **system:** reclaim crashkernel RAM, use lazy IOMMU, and polish dock/share ([f186312](https://github.com/obuntu-os/obuntu/commit/f186312c12dae4cf0837a0abf6bcc58884b1839b))
* **system:** reclaim crashkernel RAM, use lazy IOMMU, and polish dock/share ([839040c](https://github.com/obuntu-os/obuntu/commit/839040c107ea175078bcfceb724c592350e3547e))


### Refactors

* **launcher,dock:** integrate visual App Grid inside MenuOverlay with Back + Spotlight, revert dock 9-dot button ([742d2a8](https://github.com/obuntu-os/obuntu/commit/742d2a8966089beea553f53a52f336b002b3a30a))


### Documentation

* AI thread orchestration, import, Grok/OpenAI and the AI Hub window are Experimental; threads API updated ([3be2b36](https://github.com/obuntu-os/obuntu/commit/3be2b36cb6f6c5d11b4a45aa24d159f8565807df))
* align Enterprise, Cloud, Phone Companion & CE+ headings with verified status ([597ebac](https://github.com/obuntu-os/obuntu/commit/597ebac3aea5a0ccb4934ed028ad298d4a372b82))
* backport recipe kinds and gates ([9daeaa3](https://github.com/obuntu-os/obuntu/commit/9daeaa36bb58c3380d3ef1be03d1cdbd3b991105))
* **feature-status:** mark 21 Batch 7-9 VM-verified features Tested (225/230 Tested) ([d30916e](https://github.com/obuntu-os/obuntu/commit/d30916eae7339c3f194a79948484e0d266ff283b))
* **feature-status:** mark 29 verified Precision 7680, cloud, voice & networking features Tested ([fd40d3c](https://github.com/obuntu-os/obuntu/commit/fd40d3cc728846b1f1ca8948d50b138c60667e26))
* **feature-status:** mark try-browser, universal-copy-paste, convert-ubuntu & offline-install Tested (229/231 Tested; track try-macos Experimental) ([8368b17](https://github.com/obuntu-os/obuntu/commit/8368b17f3a95ea17627008258da5967bc2c7b29a))
* **feature-status:** reflect CPU personal voice tuning and cloud screenshot privacy guard ([29bfa24](https://github.com/obuntu-os/obuntu/commit/29bfa243c3eb6b805d7c557f042012376f85611a))
* **feature-status:** reflect CPU personal voice tuning and cloud screenshot privacy guard ([26936c7](https://github.com/obuntu-os/obuntu/commit/26936c7ffd05791b57695e91f00858c9e3fc00cf))
* **feature-status:** remove stale offscreen-only note from ai-hub-window description ([d17c7e9](https://github.com/obuntu-os/obuntu/commit/d17c7e95d14d9e6033e3d56ae9fc6a6e53e370b0))
* **feature-status:** verify dock-spacedock & 22 features live on Precision 7680 (230/232 Tested) ([90dbafe](https://github.com/obuntu-os/obuntu/commit/90dbafe73bdff405f46bfce4c2bf2e406753e0de))
* how the automatic backport pipeline works and how to turn it off ([0377573](https://github.com/obuntu-os/obuntu/commit/0377573301cd050b1ee84d31d5e60e79fcc7c600))
* mark 126 verified features Tested, regenerate status pages and update standalone docs ([6bf3d9c](https://github.com/obuntu-os/obuntu/commit/6bf3d9cab7dd42efa1486cbc530024a0d7cc9ca0))
* Omarchy comparison (status column generated from feature-status.json); README links the docs ([c3b9453](https://github.com/obuntu-os/obuntu/commit/c3b9453150444484f91200f133558a793921b77d))
* pattern allowance for C++ internal symbols ([78be752](https://github.com/obuntu-os/obuntu/commit/78be752dc940c68fb5fd264f83fecd0cf74662b5))
* pattern allowance for C++ internal symbols ([1920cc2](https://github.com/obuntu-os/obuntu/commit/1920cc2b0eddd2205c3b71a072ac5e8256ffec9c))
* **readme:** align honest status and Btrfs rollback copy with verified feature status ([78c71fe](https://github.com/obuntu-os/obuntu/commit/78c71fe6599b187d7951b18448e5573e4c23d8d2))
* reconcile stale claims across Windows apps, Directory, CE+, Omarchy parity, and Models docs ([2edd8b4](https://github.com/obuntu-os/obuntu/commit/2edd8b47f4277e0c68f4995a29718ee00282b215))
* reconcile stale status, package, Flea, and repo-split claims ([4debcb8](https://github.com/obuntu-os/obuntu/commit/4debcb8b38e1dec679eb42ca4b62f47a176eff23))
* **site:** align hardcoded enterprise/rollback/AI copy with verified feature status ([1316c05](https://github.com/obuntu-os/obuntu/commit/1316c05027188440dbd7b715257e501d46a16485))
* **site:** record Wave 5 features in feature-status and desktop/enterprise pages ([5ece407](https://github.com/obuntu-os/obuntu/commit/5ece4070fae00bcda68877d5b53d79d57836f13a))
* **site:** record Wave 5 live-verified features in feature-status.json and website ([85adfbf](https://github.com/obuntu-os/obuntu/commit/85adfbf13dd4acd2740ce024c9e625201ff6867b))
* **status:** promote obuntu-directory to Tested (231/232) and update site copy for Flea default ([a4a955b](https://github.com/obuntu-os/obuntu/commit/a4a955bbcbdf5f5df1054a09f89cea8c18232250))
* **status:** promote obuntu-directory to Tested (231/232) and update site copy for Flea default ([bfa5c70](https://github.com/obuntu-os/obuntu/commit/bfa5c70c4be45773f8606ff7c7b57b2999747d67))
* voice talk-over, spoken replies, Parakeet and corner indicator (measurements, limits, deploy steps) ([bb9c6d7](https://github.com/obuntu-os/obuntu/commit/bb9c6d72f8a4ee63be6d7c4405ad774136e2415b))
* vulnerability self-check (Experimental), backports now turned on by the updater, what a scan can still report without Ubuntu Pro ([7380170](https://github.com/obuntu-os/obuntu/commit/7380170b7bc1778d012b3e281d92e562411fd278))

## [1.3.0](https://github.com/obuntu-os/obuntu/compare/v1.2.0...v1.3.0) (2026-12-15)


### Features

* **iso:** full-screen guided installer that wipes the whole drive ([#5](https://github.com/obuntu-os/obuntu/issues/5)) ([d4bac34](https://github.com/obuntu-os/obuntu/commit/d4bac340156fe603f891ae2a53c98be91d5ada9a))
* **login:** graphical Quickshell greeter, tty1 login fix, qt6-wayland, obuntu.dev/fix repair ([#4](https://github.com/obuntu-os/obuntu/issues/4)) ([2d6adc7](https://github.com/obuntu-os/obuntu/commit/2d6adc7f369ff1ee3abbb80f8d228d5b59d5d6c4))


### Bug Fixes

* **iso:** install fully offline from a bundled package pool; never halt the autoinstall ([#9](https://github.com/obuntu-os/obuntu/issues/9)) ([be3a5aa](https://github.com/obuntu-os/obuntu/commit/be3a5aab9771d9719d5f756344c5a975ebc1b055))
* **network:** hand Wi-Fi to NetworkManager only so it appears quickly ([#6](https://github.com/obuntu-os/obuntu/issues/6)) ([4e8452a](https://github.com/obuntu-os/obuntu/commit/4e8452a3d940b81135447c6f05d680b9306efbd5))

## [1.2.0](https://github.com/obuntu-os/obuntu/compare/v1.1.0...v1.2.0) (2026-12-15)


### Features

* **ai,computer:** unified Super+A AI overlay, faster local VLM grounding, point-only mode & strict local-only guards ([09ebc52](https://github.com/obuntu-os/obuntu/commit/09ebc5218de71864d0c1089d95b5c6de7fcabaf8))

## [1.1.0](https://github.com/obuntu-os/obuntu/compare/v1.0.0...v1.1.0) (2026-12-15)


### Features

* add Antigravity/Cursor/Kiro/Pi/OpenCode Zen providers and weak-model computer-use upgrades ([d21e72a](https://github.com/obuntu-os/obuntu/commit/d21e72a7aaa666496eaf137aa4dc7215261bf62c))
* add live field-aware streaming OpenWhisper dictation, GVFS/Tailscale Thunar integration, and rename theme to obuntu-obsidian ([dd0aaa7](https://github.com/obuntu-os/obuntu/commit/dd0aaa71b6af6705bc87c831baa667af948c2aaa))
* add native Try Obuntu desktop runners for macOS (Apple Silicon), Windows (x64 WHPX), and Linux (KVM) ([693edc5](https://github.com/obuntu-os/obuntu/commit/693edc5741bf0271d3785e54293d8aab49e07125))
* add native Wayland mouse/drag-drop, loopback Browser CDP DOM/tabs bridge, and semantic macro replay ([0a16399](https://github.com/obuntu-os/obuntu/commit/0a163993119bba0c6320480172c9d8dc43b2cf6f))
* add obuntu-llm universal hardware profiler, 4-tier GGUF splitter, native C/C++ toolkit, and AI tuner ([c196cdf](https://github.com/obuntu-os/obuntu/commit/c196cdf0f9d8be14fcf55229e6de32ae8f257e86))
* add universal AI hub (subscriptions, APIs, local routing) and model-agnostic computer control with live HUD & OpenWhisper voice ([dd01a9b](https://github.com/obuntu-os/obuntu/commit/dd01a9b9bd840f05a90afc6b7528d2fc0f960eb3))
* add WSL2 installer, Microsoft Store MSIX packaging, SignPath policy/CI hook, and macOS Homebrew tap ([216df1b](https://github.com/obuntu-os/obuntu/commit/216df1b203cf56516d947c5b5e92af66b397b0b0))
* **apt:** package Obuntu as 5 GPG-signed obuntu-* APT packages (core, desktop, security, ai, workstation) ([1600351](https://github.com/obuntu-os/obuntu/commit/160035184e09c799a2f7327fd3a18c40a024ff71))
* **computer:** add zero-unsafe Rust waypilot-core APT package & open-source GUI model picker ([5cad5d7](https://github.com/obuntu-os/obuntu/commit/5cad5d7ab19ea175d57686a17254fb3f94de2731))
* **hosting:** migrate website, signed APT repo, and browser demo to Cloudflare Pages (obuntu.dev) + R2 (assets.obuntu.dev) ([c7a5b63](https://github.com/obuntu-os/obuntu/commit/c7a5b63d3311fc6e6083bc84a11b4f4e1490a511))
* **r2:** add zero-dependency S3v4 multipart uploader for 875 MiB browser demo image on assets.obuntu.dev ([f5d7f69](https://github.com/obuntu-os/obuntu/commit/f5d7f69c5e988ef1772fbf1a45921421e5227341))
* **themes,branding:** 10 bespoke developer wallpapers (25 themes), animated Obuntu boot splash & first-boot Share ([#2](https://github.com/obuntu-os/obuntu/issues/2)) ([221320f](https://github.com/obuntu-os/obuntu/commit/221320f81bddbc834553518cf3c8571707056c08))
* **ui,ci:** add TopBar PILOT status, native AI Hub GUI Models tab & Release Please pipeline ([bb16f9e](https://github.com/obuntu-os/obuntu/commit/bb16f9ee4d0660c7f11b96f1010eaf7f11deffd6))


### Bug Fixes

* guard AT-SPI2 bus probe against headless SIGABRT and sync baremetal keyboard/seat input ([c8e8bff](https://github.com/obuntu-os/obuntu/commit/c8e8bffb1fbd26b5dd4162b94d1950961eeba114))
* **obuntu-llm:** harden KV/VRAM/RPC math, pin Dell 7680 8 P-cores, add ik_llama.cpp & RTD3 socket proxy, fix C++ races ([62c5cd9](https://github.com/obuntu-os/obuntu/commit/62c5cd975cb45ff4cb569cf20ac437d01f057755))
* **r2:** use 25 MiB parts with automatic retry on transient connection resets ([1a88e55](https://github.com/obuntu-os/obuntu/commit/1a88e55f0c85c772ef6235dcbe87ce62a6a4454d))
* use official foundation/windows10/restrictedcapabilities XML namespace in MSIX AppxManifest ([94d8281](https://github.com/obuntu-os/obuntu/commit/94d8281be5e262729afebf3491759ceeef37205a))


### Performance Improvements

* add pure-bash ~5ms Double-Escape emergency stop and parallel grim + AT-SPI/CDP capture ([6b8150a](https://github.com/obuntu-os/obuntu/commit/6b8150ac0a5ef5a638ee2cb1f9563ea5aed38fb8))
* **obuntu-llm:** add boot NVMe E-core IRQ pinning, LUKS2 workqueue bypass, nvidia-powerd, calibrate & XFS disk-plan ([68b41e4](https://github.com/obuntu-os/obuntu/commit/68b41e42bda002bb05c4ab900411145881ba2e81))
