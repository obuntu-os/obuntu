# Changelog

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
