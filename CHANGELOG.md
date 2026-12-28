# Changelog

## [0.0.57](https://github.com/AraneaDev/daedalus/compare/v0.0.56...v0.0.57) (2026-12-28)


### Features

* **windows:** connect an integrated PowerShell pane to a dedicated Codex session and keep supervised terminals alive across worker changes ([#237](https://github.com/AraneaDev/daedalus/pull/237))
* **cli:** attach to panes and follow terminal jobs across reconnects ([#232](https://github.com/AraneaDev/daedalus/issues/232)) ([ac64157](https://github.com/AraneaDev/daedalus/commit/ac6415759f924ec77dc3bacee65a1d5335fdc39a))
* **machines:** verify terminal writes, SSH sign-in and upload destinations ([#231](https://github.com/AraneaDev/daedalus/issues/231)) ([5c75421](https://github.com/AraneaDev/daedalus/commit/5c75421707757928c0e72b5bc829d187f9056797))
* **remote:** review Git commits, stream commands and forward loopback ports ([#233](https://github.com/AraneaDev/daedalus/issues/233)) ([b52c763](https://github.com/AraneaDev/daedalus/commit/b52c763bb5c5a2b3dbdcf9232c438f5e59807fc0))
* **runtime:** add local desktop plugins and protect daemon recovery ([#235](https://github.com/AraneaDev/daedalus/issues/235)) ([20f7f92](https://github.com/AraneaDev/daedalus/commit/20f7f92970f932d32fc98d1296a24c0d8b66fb4b))
* **runtime:** support managed terminal handoff on macOS ([#236](https://github.com/AraneaDev/daedalus/issues/236)) ([eb47b01](https://github.com/AraneaDev/daedalus/commit/eb47b01edfa16f12315ce0a47c2de4dc0aeb8533))
* **terminal:** render virtual images and size new shells for their split ([#234](https://github.com/AraneaDev/daedalus/issues/234)) ([1c214c0](https://github.com/AraneaDev/daedalus/commit/1c214c0a7a1b4f005a0acf4e3817c39bb4895031))
* **workspace:** restore shells and share inbox reads across viewers ([#229](https://github.com/AraneaDev/daedalus/issues/229)) ([910b522](https://github.com/AraneaDev/daedalus/commit/910b5229f64c7c8954d29c3f6495fa6864170943))

### Dependencies

* Update Tokio to 1.55.1 ([#224](https://github.com/AraneaDev/daedalus/pull/224)), uuid to 1.30.0 ([#225](https://github.com/AraneaDev/daedalus/pull/225)), toml_edit to 0.25.22+spec-1.1.0 ([#226](https://github.com/AraneaDev/daedalus/pull/226)) and cc to 1.15.0 ([#227](https://github.com/AraneaDev/daedalus/pull/227)).

## [0.0.56](https://github.com/AraneaDev/daedalus/compare/v0.0.55...v0.0.56) (2026-12-25)


### Bug Fixes

* keep labels clear of the edges and columns in line ([#221](https://github.com/AraneaDev/daedalus/issues/221)) ([31f000b](https://github.com/AraneaDev/daedalus/commit/31f000bbfd204ec303317bf06e7e404feb318419))
* make the code pass the clippy of Rust 1.101 ([#220](https://github.com/AraneaDev/daedalus/issues/220)) ([67d6406](https://github.com/AraneaDev/daedalus/commit/67d6406afdba454102e53b3f83403b5308b68802))

## [0.0.55](https://github.com/AraneaDev/daedalus/compare/v0.0.54...v0.0.55) (2026-12-17)


### Features

* **ui:** clarify workbench navigation, settings and agent coordination ([#211](https://github.com/AraneaDev/daedalus/issues/211)) ([c88fbcc](https://github.com/AraneaDev/daedalus/commit/c88fbcc974ffc33c2a861e1f038d71d8379ff32a))


### Bug Fixes

* **workspace:** protect agent drafts, settings and reviewed worktree cleanup ([#213](https://github.com/AraneaDev/daedalus/issues/213)) ([97a2eea](https://github.com/AraneaDev/daedalus/commit/97a2eeaa0e8e96f0916f3e4bcb4cbaaf28f5a3d9))

## [0.0.54](https://github.com/AraneaDev/daedalus/compare/v0.0.53...v0.0.54) (2026-12-16)


### Features

* add terminal copy mode, clipboard screenshots and pane controls ([#196](https://github.com/AraneaDev/daedalus/issues/196)) ([ce45dee](https://github.com/AraneaDev/daedalus/commit/ce45dee123b52a38efc4cc08bcf5797d75199d15))
* coordinate helpers and persist guarded automation rules ([#200](https://github.com/AraneaDev/daedalus/issues/200)) ([31b5c13](https://github.com/AraneaDev/daedalus/commit/31b5c1359eda4b6cecaf427ab7ebb00b7a2a5426))
* explain agent detection and verify signed rule updates ([#208](https://github.com/AraneaDev/daedalus/issues/208)) ([4502218](https://github.com/AraneaDev/daedalus/commit/4502218823429bdc908ef1fa0aacc294c0160a65))
* extend agent workflows, owner controls and terminal graphics ([#210](https://github.com/AraneaDev/daedalus/issues/210)) ([8fc4851](https://github.com/AraneaDev/daedalus/commit/8fc4851274429ecce3fc0e46af396aca34c7749d))
* manage agent hooks and verify recovery identities ([#209](https://github.com/AraneaDev/daedalus/issues/209)) ([7b2c889](https://github.com/AraneaDev/daedalus/commit/7b2c889e99f9cc84e7bb4bcd99ed85f6ce5309a8))
* manage named daemons, temporary machines and terminal preview links ([#202](https://github.com/AraneaDev/daedalus/issues/202)) ([9e62481](https://github.com/AraneaDev/daedalus/commit/9e6248101da0104e5ec87e92faecd09e04864928))
* organize workspace terminals and move running shells ([#197](https://github.com/AraneaDev/daedalus/issues/197)) ([626297d](https://github.com/AraneaDev/daedalus/commit/626297d7656ae0b7147da3adcea9126de522f0c7))
* personalize shortcuts, labels, themes and notifications ([#198](https://github.com/AraneaDev/daedalus/issues/198)) ([16fa83e](https://github.com/AraneaDev/daedalus/commit/16fa83e7ffc8af5144cbe680a37019ec14ae8843))
* place live shells and navigate panes and agents in a selected viewer ([#206](https://github.com/AraneaDev/daedalus/issues/206)) ([5079066](https://github.com/AraneaDev/daedalus/commit/5079066ee1876e3a954893748a8726e0a21e108f))
* render bounded inline terminal graphics in desktop and browser panes ([#201](https://github.com/AraneaDev/daedalus/issues/201)) ([ec75898](https://github.com/AraneaDev/daedalus/commit/ec75898c6b8dacadfdf262b59951baf911578770))
* require owner grants for machine files and confirm each one-shot command ([#204](https://github.com/AraneaDev/daedalus/issues/204)) ([35b94fa](https://github.com/AraneaDev/daedalus/commit/35b94fa377746c1392f07118f2b3fe94e6f086be))
* review changes, recover tasks and work across connected machines ([#192](https://github.com/AraneaDev/daedalus/issues/192)) ([fb51f41](https://github.com/AraneaDev/daedalus/commit/fb51f416ff6ac65912b1915bca2a83385a010562))
* review worktree targets and close workspace groups safely ([#207](https://github.com/AraneaDev/daedalus/issues/207)) ([2c67609](https://github.com/AraneaDev/daedalus/commit/2c676099d5c5651427d534a7de3f5e01f798f4ab))
* select across terminal history and route right-clicks per pane ([#205](https://github.com/AraneaDev/daedalus/issues/205)) ([a5dd5fd](https://github.com/AraneaDev/daedalus/commit/a5dd5fd98fbd2cedf7310e34c09d438e205e39ec))
* share agent launch templates and explain provider setup and recovery ([#199](https://github.com/AraneaDev/daedalus/issues/199)) ([e2ca7f2](https://github.com/AraneaDev/daedalus/commit/e2ca7f281e3c447893eb1f11276c505b5530cd4c))
* verify ARM64 installs and manage machine updates and live handoff ([#203](https://github.com/AraneaDev/daedalus/issues/203)) ([cff5d60](https://github.com/AraneaDev/daedalus/commit/cff5d607922ebabb1be61a86d083b17d60f96914))

## [0.0.53](https://github.com/AraneaDev/daedalus/compare/v0.0.52...v0.0.53) (2026-12-15)


### Features

* add a cross-workspace agent inbox and shared terminal pins ([#170](https://github.com/AraneaDev/daedalus/issues/170)) ([d3e182c](https://github.com/AraneaDev/daedalus/commit/d3e182c44594a32aad515c93b8737a90a13ad894))
* automate runner reports and track approved helpers ([#175](https://github.com/AraneaDev/daedalus/issues/175)) ([47f84bb](https://github.com/AraneaDev/daedalus/commit/47f84bba47ac67e810d38f7c970fca684a1a8f5b))
* capture desktop windows and bridge typed actions over standard streams ([#177](https://github.com/AraneaDev/daedalus/issues/177)) ([06cfb30](https://github.com/AraneaDev/daedalus/commit/06cfb3014390f287961c5956df23af450795368f))
* install verified packages and upgrade clients and live Linux runners ([#178](https://github.com/AraneaDev/daedalus/issues/178)) ([deb2c01](https://github.com/AraneaDev/daedalus/commit/deb2c01737363df6f494c672a7b2b0010ef7d571))
* manage and switch between monitored SSH machines ([#176](https://github.com/AraneaDev/daedalus/issues/176)) ([9e1afaf](https://github.com/AraneaDev/daedalus/commit/9e1afafff1c1b2faa1414c390eaff1b07f386f12))
* organize terminals by task and personalize the workbench ([#174](https://github.com/AraneaDev/daedalus/issues/174)) ([8968f7d](https://github.com/AraneaDev/daedalus/commit/8968f7d2c8b3b11ee12a05dc41dea812172211ac))
* recover individual terminals after a daemon restart ([#173](https://github.com/AraneaDev/daedalus/issues/173)) ([6b63064](https://github.com/AraneaDev/daedalus/commit/6b63064f7f00cd3e983de9758c5e297fe46eb282))
* report program status and open waiting terminals from alerts ([#171](https://github.com/AraneaDev/daedalus/issues/171)) ([29c5b2a](https://github.com/AraneaDev/daedalus/commit/29c5b2af1050d3013190a2cbd6825abd0e43affa))
* run any saved preset in either side panel ([#172](https://github.com/AraneaDev/daedalus/issues/172)) ([8dce25e](https://github.com/AraneaDev/daedalus/commit/8dce25e11a123a9f3faaadbc742350002f3b3da2))


### Bug Fixes

* **daemon:** reject stale Windows parent PIDs during workspace discovery ([#168](https://github.com/AraneaDev/daedalus/issues/168)) ([98e0858](https://github.com/AraneaDev/daedalus/commit/98e08588c23525c1e0667728dd42ea1af75a1707))

## [0.0.52](https://github.com/AraneaDev/daedalus/compare/v0.0.51...v0.0.52) (2026-12-11)


### Bug Fixes

* close the deferred agent team and Agent Board findings ([#155](https://github.com/AraneaDev/daedalus/issues/155)) ([19031da](https://github.com/AraneaDev/daedalus/commit/19031daca8e36e823e80ba312ae4df9bb1fddd04))

## [0.0.51](https://github.com/AraneaDev/daedalus/compare/v0.0.50...v0.0.51) (2026-12-11)


### Features

* start agent teams from a one-screen Agent Board ([#153](https://github.com/AraneaDev/daedalus/issues/153)) ([44ae577](https://github.com/AraneaDev/daedalus/commit/44ae5770ccedd2cb6d73e1b10085a5574e8a82f0))

## [0.0.50](https://github.com/AraneaDev/daedalus/compare/v0.0.49...v0.0.50) (2026-12-10)


### Features

* make the agent bus easy for agents ([#151](https://github.com/AraneaDev/daedalus/issues/151)) ([169272b](https://github.com/AraneaDev/daedalus/commit/169272b51585ce9ed1c6725dbb51449442e933f8))

## [0.0.49](https://github.com/AraneaDev/daedalus/compare/v0.0.48...v0.0.49) (2026-12-09)


### Features

* **ui:** make the Agent Board roomy and calm on desktop ([#148](https://github.com/AraneaDev/daedalus/issues/148)) ([ef44cc6](https://github.com/AraneaDev/daedalus/commit/ef44cc6f1f2819b4fb53c49b8ca94d040d6c3193))


### Bug Fixes

* offer Stop workspace while Compose containers run ([#147](https://github.com/AraneaDev/daedalus/issues/147)) ([198f4a8](https://github.com/AraneaDev/daedalus/commit/198f4a885c93d5b1efa88662b56632e5ab34ef4d))
* **ui:** open web links in the browser on Windows ([#150](https://github.com/AraneaDev/daedalus/issues/150)) ([fe5a475](https://github.com/AraneaDev/daedalus/commit/fe5a475c304845a17d776eefca67a651d5e605a2))

## [0.0.48](https://github.com/AraneaDev/daedalus/compare/v0.0.47...v0.0.48) (2026-12-09)


### Features

* reorder projects in the sidebar, name Docker in the container badge ([#140](https://github.com/AraneaDev/daedalus/issues/140)) ([a57df57](https://github.com/AraneaDev/daedalus/commit/a57df5799010ab9eac876ff306cd562054d5e2d8))
* stop and start a whole workspace ([#141](https://github.com/AraneaDev/daedalus/issues/141)) ([8415eed](https://github.com/AraneaDev/daedalus/commit/8415eed62788e3c2b1cd95fa3e9c716750d0340e))
* widen the sidebar from 240 to 300 pixels ([#143](https://github.com/AraneaDev/daedalus/issues/143)) ([371b12a](https://github.com/AraneaDev/daedalus/commit/371b12ad33c40429964cdf16fc32fa3db57034f3))


### Bug Fixes

* **deps:** move serde off the yanked 1.0.229 ([#146](https://github.com/AraneaDev/daedalus/issues/146)) ([5bfc26f](https://github.com/AraneaDev/daedalus/commit/5bfc26ffa5f97ec78e0b8a8e1b0b54f91e07214f))
* launch the saved setup when starting default terminals ([#142](https://github.com/AraneaDev/daedalus/issues/142)) ([8d29311](https://github.com/AraneaDev/daedalus/commit/8d293112edb4bf2bbcda9344404323744091cf73))

## [0.0.47](https://github.com/AraneaDev/daedalus/compare/v0.0.46...v0.0.47) (2026-12-08)


### Bug Fixes

* **daemon:** stop the pane scope on teardown ([#137](https://github.com/AraneaDev/daedalus/issues/137)) ([bcc49ef](https://github.com/AraneaDev/daedalus/commit/bcc49ef7df0e824616038989e709af3ba7fac3f4))


### Refactoring

* remove test-only import cycles ([#138](https://github.com/AraneaDev/daedalus/issues/138)) ([5624b8d](https://github.com/AraneaDev/daedalus/commit/5624b8d0255133f28875df99da2851308b5f7c41))

## [0.0.46](https://github.com/AraneaDev/daedalus/compare/v0.0.45...v0.0.46) (2026-12-07)


### Bug Fixes

* keep ghostty anchors across screen switches and give shared lists one source ([#132](https://github.com/AraneaDev/daedalus/issues/132)) ([8fff97e](https://github.com/AraneaDev/daedalus/commit/8fff97efb02a0a5e87410f1198f90ea9a1703de3))
* keep pasted UTF-8 intact and give status, role and agent lists one source ([#134](https://github.com/AraneaDev/daedalus/issues/134)) ([79abb67](https://github.com/AraneaDev/daedalus/commit/79abb67232772fd94117d3d126d5aeaf227c4fcf))


### Refactoring

* decompose pass 6 ([#135](https://github.com/AraneaDev/daedalus/issues/135)) ([fd034d6](https://github.com/AraneaDev/daedalus/commit/fd034d61baf2169192399e2365c6fca089bdfd7b))
* decompose pass 7 ([#136](https://github.com/AraneaDev/daedalus/issues/136)) ([2422cee](https://github.com/AraneaDev/daedalus/commit/2422ceefaa6a0e035f9effe0a207c4f2acb6ad50))

## [0.0.45](https://github.com/AraneaDev/daedalus/compare/v0.0.44...v0.0.45) (2026-12-07)


### Bug Fixes

* clear stale failure traces, answer panicked lanes and split oversized modules ([#129](https://github.com/AraneaDev/daedalus/issues/129)) ([17285a6](https://github.com/AraneaDev/daedalus/commit/17285a66929cf704ed7800949a2441bf3882b87f))
* keep terminal anchors valid across alt-screen apps and split the remaining large modules ([#131](https://github.com/AraneaDev/daedalus/issues/131)) ([d9c20ec](https://github.com/AraneaDev/daedalus/commit/d9c20ec57ae2962eab6b3944e3327220129ac94a))

## [0.0.44](https://github.com/AraneaDev/daedalus/compare/v0.0.43...v0.0.44) (2026-12-06)


### Bug Fixes

* keep listeners and lane tasks resilient and split oversized UI, daemon and workbench modules ([#127](https://github.com/AraneaDev/daedalus/issues/127)) ([a184b38](https://github.com/AraneaDev/daedalus/commit/a184b3889018ac6fb945f306bc60bd7e9f7590a4))
* send lane failure events when a bridge lane task panics ([#128](https://github.com/AraneaDev/daedalus/issues/128)) ([d9a0dbe](https://github.com/AraneaDev/daedalus/commit/d9a0dbef2ce7169d1e7b882f62653fb972c0012c))


### Refactoring

* break the UI import cycle and split oversized UI and daemon modules ([#125](https://github.com/AraneaDev/daedalus/issues/125)) ([acae0e4](https://github.com/AraneaDev/daedalus/commit/acae0e4ff0d3f6f9ef73079c79781cbc597021f4))

## [0.0.43](https://github.com/AraneaDev/daedalus/compare/v0.0.42...v0.0.43) (2026-12-05)


### Bug Fixes

* preserve workbench state and organize feature modules ([#123](https://github.com/AraneaDev/daedalus/issues/123)) ([69d6994](https://github.com/AraneaDev/daedalus/commit/69d699477a269e5c7a7adea87b9e6658441a3be0))

## [0.0.42](https://github.com/AraneaDev/daedalus/compare/v0.0.41...v0.0.42) (2026-12-05)


### Bug Fixes

* preserve workbench state and organize modules ([#120](https://github.com/AraneaDev/daedalus/issues/120)) ([1425250](https://github.com/AraneaDev/daedalus/commit/14252509428c48d865ba8a3e6e11764b4d089481))

## [0.0.41](https://github.com/AraneaDev/daedalus/compare/v0.0.40...v0.0.41) (2026-12-05)


### Bug Fixes

* integrate the six pending dependency updates ([#118](https://github.com/AraneaDev/daedalus/issues/118)) ([25e348d](https://github.com/AraneaDev/daedalus/commit/25e348de88c2662b73bf5e63720c2bf300b97e3f))

## [0.0.40](https://github.com/AraneaDev/daedalus/compare/v0.0.39...v0.0.40) (2026-12-04)


### Bug Fixes

* remediate comprehensive audit findings ([#109](https://github.com/AraneaDev/daedalus/issues/109)) ([abd6b23](https://github.com/AraneaDev/daedalus/commit/abd6b232de1a5d8ff3755543625de5614af8e0e1))

## [0.0.39](https://github.com/AraneaDev/daedalus/compare/v0.0.38...v0.0.39) (2026-12-04)


### Bug Fixes

* **ui:** retain the workspace shell on the Agent Board ([#107](https://github.com/AraneaDev/daedalus/issues/107)) ([de9cf88](https://github.com/AraneaDev/daedalus/commit/de9cf88e91a71fe139896c69c33b9b5d5e9e34f5))

## [0.0.38](https://github.com/AraneaDev/daedalus/compare/v0.0.37...v0.0.38) (2026-12-04)


### Features

* **workbench:** improve web and desktop workflow parity ([#105](https://github.com/AraneaDev/daedalus/issues/105)) ([0fa041c](https://github.com/AraneaDev/daedalus/commit/0fa041ca4cd60c2704e238860f08c77beb12da05))

## [0.0.37](https://github.com/AraneaDev/daedalus/compare/v0.0.36...v0.0.37) (2026-12-04)


### Features

* **web:** integrate the Agent Board into the Workbench ([#103](https://github.com/AraneaDev/daedalus/issues/103)) ([fe54ec9](https://github.com/AraneaDev/daedalus/commit/fe54ec97ef9e6b8d420134bf5afd259980f67fa2))

## [0.0.36](https://github.com/AraneaDev/daedalus/compare/v0.0.35...v0.0.36) (2026-12-03)


### Bug Fixes

* remediate codebase scorecard findings ([#101](https://github.com/AraneaDev/daedalus/issues/101)) ([a2a2d02](https://github.com/AraneaDev/daedalus/commit/a2a2d024304c9c8848392d8f8be35702551b0d12))

## [0.0.35](https://github.com/AraneaDev/daedalus/compare/v0.0.34...v0.0.35) (2026-12-03)


### Bug Fixes

* **ci:** keep the screenshot X display available ([#99](https://github.com/AraneaDev/daedalus/issues/99)) ([2e67de4](https://github.com/AraneaDev/daedalus/commit/2e67de4f151769c8e3a1f52e259a2ccd632e1214))

## [0.0.34](https://github.com/AraneaDev/daedalus/compare/v0.0.33...v0.0.34) (2026-12-03)


### Bug Fixes

* **workbench:** align dialog layout and keyboard controls ([#96](https://github.com/AraneaDev/daedalus/issues/96)) ([b221864](https://github.com/AraneaDev/daedalus/commit/b221864dc65eeab850e26239ef28df559ba42e44))

## [0.0.33](https://github.com/AraneaDev/daedalus/compare/v0.0.32...v0.0.33) (2026-12-03)


### Features

* **workbench:** improve widget ordering and participant task navigation ([#93](https://github.com/AraneaDev/daedalus/issues/93)) ([344bdb9](https://github.com/AraneaDev/daedalus/commit/344bdb93b363cf286737d831cd2201139095e86a))

## [0.0.32](https://github.com/AraneaDev/daedalus/compare/v0.0.31...v0.0.32) (2026-12-02)


### Features

* **workbench:** align desktop and web controls and previews ([#91](https://github.com/AraneaDev/daedalus/issues/91)) ([a5a4312](https://github.com/AraneaDev/daedalus/commit/a5a43128abfed63487ccdaec946a575daa38c3ab))

## [0.0.31](https://github.com/AraneaDev/daedalus/compare/v0.0.30...v0.0.31) (2026-12-01)


### Bug Fixes

* soften keyboard focus styling across the workbench ([#89](https://github.com/AraneaDev/daedalus/issues/89)) ([bd3e751](https://github.com/AraneaDev/daedalus/commit/bd3e7513cc7a3a124003a35b333d0e2519711e55))

## [0.0.30](https://github.com/AraneaDev/daedalus/compare/v0.0.29...v0.0.30) (2026-12-01)


### Features

* align desktop and browser widgets and dialogs ([#87](https://github.com/AraneaDev/daedalus/issues/87)) ([b9bddfb](https://github.com/AraneaDev/daedalus/commit/b9bddfbc194fbc380be31b3dd2a3d1023b7e1e2d))

## [0.0.29](https://github.com/AraneaDev/daedalus/compare/v0.0.28...v0.0.29) (2026-12-01)


### Features

* refresh Daedalus visual identity ([#85](https://github.com/AraneaDev/daedalus/issues/85)) ([0e615ba](https://github.com/AraneaDev/daedalus/commit/0e615ba4baef41035027e6d0a78c4dac9c1ce22a))

## [0.0.28](https://github.com/AraneaDev/daedalus/compare/v0.0.27...v0.0.28) (2026-11-30)


### Bug Fixes

* harden workbench runtime and verification ([#82](https://github.com/AraneaDev/daedalus/issues/82)) ([b94c676](https://github.com/AraneaDev/daedalus/commit/b94c6762a2860cc41ee3a6793ba2f93cbaf13b66))

## [0.0.27](https://github.com/AraneaDev/daedalus/compare/v0.0.26...v0.0.27) (2026-11-30)


### Features

* **workbench:** improve agent coordination and terminal reliability ([#80](https://github.com/AraneaDev/daedalus/issues/80)) ([a3e8d7a](https://github.com/AraneaDev/daedalus/commit/a3e8d7a8ff6326f28e9e9799e6c988cc213d5d97))
* **workbench:** make Agent Board a workspace destination ([#78](https://github.com/AraneaDev/daedalus/issues/78)) ([7a026c7](https://github.com/AraneaDev/daedalus/commit/7a026c7bb4465410412ee88f1e19790695f0534a))

## [0.0.26](https://github.com/AraneaDev/daedalus/compare/v0.0.25...v0.0.26) (2026-11-29)


### Features

* **workbench:** add lead-proposed agent plans ([#76](https://github.com/AraneaDev/daedalus/issues/76)) ([9c5a86b](https://github.com/AraneaDev/daedalus/commit/9c5a86b6377cfddbb5e98509cd5fd541f3a606ea))

## [0.0.25](https://github.com/AraneaDev/daedalus/compare/v0.0.24...v0.0.25) (2026-11-29)


### Features

* **workbench:** add native and browser action parity ([#72](https://github.com/AraneaDev/daedalus/issues/72)) ([9e0a69c](https://github.com/AraneaDev/daedalus/commit/9e0a69cd42e11d861baf3e1075a3cd3b57423963))

## [0.0.24](https://github.com/AraneaDev/daedalus/compare/v0.0.23...v0.0.24) (2026-11-28)


### Features

* add agent coordination and refresh the workbench ([#69](https://github.com/AraneaDev/daedalus/issues/69)) ([ed5ab24](https://github.com/AraneaDev/daedalus/commit/ed5ab247658f30376413032691d50268175f2f8a))

## [0.0.23](https://github.com/AraneaDev/daedalus/compare/v0.0.22...v0.0.23) (2026-11-28)


### Features

* add configurable workspace widgets and pane examples ([#67](https://github.com/AraneaDev/daedalus/issues/67)) ([ab7aeb9](https://github.com/AraneaDev/daedalus/commit/ab7aeb99ac1accc8900e8fcc6c2aff69169609dd))

## [0.0.22](https://github.com/AraneaDev/daedalus/compare/v0.0.21...v0.0.22) (2026-11-27)


### Features

* improve workspace launch and reliability ([#58](https://github.com/AraneaDev/daedalus/issues/58)) ([95f2f61](https://github.com/AraneaDev/daedalus/commit/95f2f61f65781db7d680511092e4d261fb458b51))


### Bug Fixes

* address scorecard follow-up findings ([#60](https://github.com/AraneaDev/daedalus/issues/60)) ([549fce0](https://github.com/AraneaDev/daedalus/commit/549fce0e512d91379a6e494a74db4e1fd7c4e379))
* separate workbench lifecycle and desktop responsibilities ([#61](https://github.com/AraneaDev/daedalus/issues/61)) ([3f36c6a](https://github.com/AraneaDev/daedalus/commit/3f36c6aed13fe3ef270544dc4eb3b00c9ac24270))

## [0.0.21](https://github.com/AraneaDev/daedalus/compare/v0.0.20...v0.0.21) (2026-11-26)


### Bug Fixes

* improve workbench reliability and accessibility ([#56](https://github.com/AraneaDev/daedalus/issues/56)) ([e06dfb0](https://github.com/AraneaDev/daedalus/commit/e06dfb07d4976465e52adb05162ead1ccfc15c5b))

## [0.0.20](https://github.com/AraneaDev/daedalus/compare/v0.0.19...v0.0.20) (2026-11-25)


### Features

* add custom widgets and portable workspaces ([#54](https://github.com/AraneaDev/daedalus/issues/54)) ([21fd1f6](https://github.com/AraneaDev/daedalus/commit/21fd1f61ee70a1cb9715bbcd31bd7c9030a8ed00))

## [0.0.19](https://github.com/AraneaDev/daedalus/compare/v0.0.18...v0.0.19) (2026-11-25)


### Features

* configure workspace widgets and highlight waiting agents ([#52](https://github.com/AraneaDev/daedalus/issues/52)) ([7cdea0a](https://github.com/AraneaDev/daedalus/commit/7cdea0a3f00c3bffdf7b4dae758ebe37fb89290c))

## [0.0.18](https://github.com/AraneaDev/daedalus/compare/v0.0.17...v0.0.18) (2026-11-25)


### Bug Fixes

* restore terminal interaction and daemon recovery ([#50](https://github.com/AraneaDev/daedalus/issues/50)) ([12096ba](https://github.com/AraneaDev/daedalus/commit/12096baae808c1773b3dea434d06234d15ce0c48))

## [0.0.17](https://github.com/AraneaDev/daedalus/compare/v0.0.16...v0.0.17) (2026-11-25)


### Features

* expose split controls and Cargo presets in the workbench ([#48](https://github.com/AraneaDev/daedalus/issues/48)) ([bf82a0f](https://github.com/AraneaDev/daedalus/commit/bf82a0fc8b589e9acf7424a769d1fb4dc398634c))

## [0.0.16](https://github.com/AraneaDev/daedalus/compare/v0.0.15...v0.0.16) (2026-11-24)


### Features

* extend the native workbench with terminal insights ([#46](https://github.com/AraneaDev/daedalus/issues/46)) ([d5113a9](https://github.com/AraneaDev/daedalus/commit/d5113a910b0051d9ebe2ffa5019acfa020a45798))

## [0.0.15](https://github.com/AraneaDev/daedalus/compare/v0.0.14...v0.0.15) (2026-11-24)


### Features

* refresh native workbench typography and layout ([#45](https://github.com/AraneaDev/daedalus/issues/45)) ([9a8e04d](https://github.com/AraneaDev/daedalus/commit/9a8e04d32713b5466cb3f4a07ca37ae96ff99c3a))
* remember recent projects and share project setup across clients ([#43](https://github.com/AraneaDev/daedalus/issues/43)) ([746d014](https://github.com/AraneaDev/daedalus/commit/746d0146f87353604e1fd450ea0be1f10f194e33))

## [0.0.14](https://github.com/AraneaDev/daedalus/compare/v0.0.13...v0.0.14) (2026-11-24)


### Features

* guide first-run workspace setup and surface failed runs ([#41](https://github.com/AraneaDev/daedalus/issues/41)) ([0a1bea4](https://github.com/AraneaDev/daedalus/commit/0a1bea41a106a18bec03136c2d98708df11cdb30))

## [0.0.13](https://github.com/AraneaDev/daedalus/compare/v0.0.12...v0.0.13) (2026-11-23)


### Bug Fixes

* **windows:** show setup text and launch the workbench without extra consoles ([#39](https://github.com/AraneaDev/daedalus/issues/39)) ([cd7221c](https://github.com/AraneaDev/daedalus/commit/cd7221c79961f003225d70ae180fb40ad0e32b17))

## [0.0.12](https://github.com/AraneaDev/daedalus/compare/v0.0.11...v0.0.12) (2026-11-23)


### Bug Fixes

* **packaging:** show a setup wizard for the Windows installer ([#37](https://github.com/AraneaDev/daedalus/issues/37)) ([9c195cc](https://github.com/AraneaDev/daedalus/commit/9c195ccfc5435e6557b0f9941b55243d30757f08))

## [0.0.11](https://github.com/AraneaDev/daedalus/compare/v0.0.10...v0.0.11) (2026-11-23)


### Features

* **ui:** ship the agent-first workbench and accessible terminal workflows ([#35](https://github.com/AraneaDev/daedalus/issues/35)) ([2a5a68f](https://github.com/AraneaDev/daedalus/commit/2a5a68f3bd4f89e3bfb86d70c6173c9d48ab13e6))

## [0.0.10](https://github.com/AraneaDev/daedalus/compare/v0.0.9...v0.0.10) (2026-11-23)


### Features

* **packaging:** ship an Arch Linux pacman package ([#32](https://github.com/AraneaDev/daedalus/issues/32)) ([eb5ac7b](https://github.com/AraneaDev/daedalus/commit/eb5ac7b4371dc22cc06fa2a834c26c03cad0f5c7))


### Bug Fixes

* improve workbench accessibility, terminal behavior and session reliability ([#34](https://github.com/AraneaDev/daedalus/issues/34)) ([24e86cd](https://github.com/AraneaDev/daedalus/commit/24e86cdc584796b00e78ee37f07054278a9a58a4))

## [0.0.9](https://github.com/AraneaDev/daedalus/compare/v0.0.8...v0.0.9) (2026-11-23)


### Bug Fixes

* restore terminal cursor and preserve pane output and scrollback ordering ([#30](https://github.com/AraneaDev/daedalus/issues/30)) ([5e29603](https://github.com/AraneaDev/daedalus/commit/5e29603bf02cb4c0dec5a0d1986a8952c6de99ae))

## [0.0.8](https://github.com/AraneaDev/daedalus/compare/v0.0.7...v0.0.8) (2026-11-22)


### Bug Fixes

* preserve workspace and agent state across lifecycle operations ([#28](https://github.com/AraneaDev/daedalus/issues/28)) ([6aaf604](https://github.com/AraneaDev/daedalus/commit/6aaf604fee611e5c15939b79c30fa109d16eaa31))

## [0.0.7](https://github.com/AraneaDev/daedalus/compare/v0.0.6...v0.0.7) (2026-11-22)


### Features

* ship downloadable native installers ([#26](https://github.com/AraneaDev/daedalus/issues/26)) ([7037607](https://github.com/AraneaDev/daedalus/commit/70376076c27a482481e4642f931a41c6764724cb))

## [0.0.6](https://github.com/AraneaDev/daedalus/compare/v0.0.5...v0.0.6) (2026-11-22)


### Features

* add remote daemon sessions and workspace actions ([#24](https://github.com/AraneaDev/daedalus/issues/24)) ([1432d74](https://github.com/AraneaDev/daedalus/commit/1432d74b195ad39aa57828879b61364f3b03f5f0))

## [0.0.5](https://github.com/AraneaDev/daedalus/compare/v0.0.4...v0.0.5) (2026-11-22)


### Features

* add Windows native support, Named Pipes, WSL2 bridge, and tri-platform CI (v0.0.5) ([#22](https://github.com/AraneaDev/daedalus/issues/22)) ([e3fe4a5](https://github.com/AraneaDev/daedalus/commit/e3fe4a565e7c63a09b9c665569e3f4963be404fb))

## [0.0.4](https://github.com/AraneaDev/daedalus/compare/v0.0.3...v0.0.4) (2026-11-22)


### Features

* add macOS native support and Apple Silicon release packaging (v0.0.4) ([#20](https://github.com/AraneaDev/daedalus/issues/20)) ([6983d51](https://github.com/AraneaDev/daedalus/commit/6983d5119be687e33b9cb247def52480acb5ecd7))

## [0.0.3](https://github.com/AraneaDev/daedalus/compare/v0.0.2...v0.0.3) (2026-11-21)


### Features

* deeper agent and worktree workflows (v0.0.3) ([#18](https://github.com/AraneaDev/daedalus/issues/18)) ([2f59882](https://github.com/AraneaDev/daedalus/commit/2f59882b2d173a39382970db48ca97e48bbc6200))

## [0.0.2](https://github.com/AraneaDev/daedalus/compare/v0.0.1...v0.0.2) (2026-11-21)


### Features

* daily-driver workbench (v0.0.2) ([#16](https://github.com/AraneaDev/daedalus/issues/16)) ([8595c2b](https://github.com/AraneaDev/daedalus/commit/8595c2bc1bbb3df66a9a0dbfef6f96f3699159e4))

## 0.0.1 (2026-11-21)


### Features

* add GetScrollback RPC and VtEngine scrollback window support ([eccfcbd](https://github.com/AraneaDev/daedalus/commit/eccfcbd9b1ae41ccc01e62ea7d3db3bd06b34d04))
* **ctl:** add daedalus-ctl CLI smoke client and end-to-end smoke tests ([caeead4](https://github.com/AraneaDev/daedalus/commit/caeead448388f609e66a107ed91a17b3951c8dd1))
* **ctl:** add worktree list/create, compose-down, and external status publish commands ([c5ae926](https://github.com/AraneaDev/daedalus/commit/c5ae926f8d475f63c5e7a421a12954f9868155a3))
* **daedalusd:** add bollard Docker health and /proc/net/tcp local bound-port monitor ([5f8965d](https://github.com/AraneaDev/daedalus/commit/5f8965dddbb7284dd462f3137fb679abe23c4361))
* **daedalusd:** add git worktree discovery and isolated worktree creation ([37ac96b](https://github.com/AraneaDev/daedalus/commit/37ac96be69c14cc621ea69c1f18a04e88643ac2a))
* **daedalusd:** add non-destructive bash/zsh OSC 7 and OSC 133 shell integration ([1e7699b](https://github.com/AraneaDev/daedalus/commit/1e7699b19a617bbd77ea1b706a97c2be9a714877))
* **daedalusd:** add PaneActor with 60Hz delta coalescing and in-memory Registry ([cd00972](https://github.com/AraneaDev/daedalus/commit/cd0097203cc9b6004526ff1d892f53a0a19d417f))
* **daedalusd:** add port-offset allocator, env remapper, and Compose override generator ([d6b4323](https://github.com/AraneaDev/daedalus/commit/d6b432390ce9686acde0b8477297994ed3bd46a1))
* **daedalusd:** add process isolation supervisor with systemd-scope and pgid teardown ([7de3dd8](https://github.com/AraneaDev/daedalus/commit/7de3dd8f363577994d7949d73d2415154bfdac62))
* **daedalusd:** add Unix socket server, main binary, and OSC 133 integration tests ([d8b7c49](https://github.com/AraneaDev/daedalus/commit/d8b7c49c7625b3c68fb339a0bc765befabe094da))
* **daedalusd:** wire worktrees, port/Compose isolation, runtime monitor, and NDJSON status hook ([845286f](https://github.com/AraneaDev/daedalus/commit/845286ff75754ba7f519a1911cfe7c81dd7a20e0))
* **proto:** add Phase 3 worktree, runtime port/container, and external status protocol types ([a7fa32c](https://github.com/AraneaDev/daedalus/commit/a7fa32ce2b18b79cb2b4151a334ffc9c4eded73a))
* **proto:** add workspace, domain types, RPC schema, and MessagePack codec ([624ac35](https://github.com/AraneaDev/daedalus/commit/624ac350edd0bf1d3c4a7e1ec4e5d9b2fd8f76dd))
* **ui:** add AppState grid cache, AgentPreset picker, and text selection ([0e1c04c](https://github.com/AraneaDev/daedalus/commit/0e1c04cd1bc34ce3f3baff10b33508a04328c718))
* **ui:** add async DaemonBridge with auto-spawn, 3-pane bootstrap, and failure forwarding ([a4bffd4](https://github.com/AraneaDev/daedalus/commit/a4bffd40e120127cb62d607c87630bc525985a74))
* **ui:** add keyboard chord dispatcher, VT encoder, and failure-trace formatter ([06bbe44](https://github.com/AraneaDev/daedalus/commit/06bbe441b266577eee606eae88a2ed0f42776a07))
* **ui:** add two-pass wgpu instanced quad and glyphon text renderer ([fc83cb8](https://github.com/AraneaDev/daedalus/commit/fc83cb8ee3c80840296335271f3a64cf944f55c2))
* **ui:** scaffold daedalus-ui with theme palette and 3-pane semantic layout ([a6df75b](https://github.com/AraneaDev/daedalus/commit/a6df75b13f8d7afc4f2e4a886b911a28eccd315c))
* **ui:** surface git branch, ports, Docker health, external badges, and Ctrl+Shift+W worktree modal ([bd4b7d7](https://github.com/AraneaDev/daedalus/commit/bd4b7d77dce6fe06f1f3e6fff50f0e412c3326cf))
* **ui:** wire winit ApplicationHandler event loop, clipboard, and daedalus-ui binary ([65d0712](https://github.com/AraneaDev/daedalus/commit/65d071205b088cc9a5b61d3fac152a83027c6b65))
* **vt:** add CommandTracker failure slicing and feature-gated libghostty-vt FFI ([d79ffde](https://github.com/AraneaDev/daedalus/commit/d79ffde42bdaea029a0e49e11d91b2f9a4806db2))
* **vt:** add VtEngine trait, scrollback grid, and BuiltinVt backend ([620bef6](https://github.com/AraneaDev/daedalus/commit/620bef6d9b5d0eb54ae824fe353d427c99a4144e))


### Bug Fixes

* address phase 1 final code review findings ([bf5ce07](https://github.com/AraneaDev/daedalus/commit/bf5ce0731f0594a4dfcfc202e26d7dcef451a03c))
* address phase 3 final code review findings ([e2e6c2e](https://github.com/AraneaDev/daedalus/commit/e2e6c2ed279c2773473ad2a8f6a31bdfddcdcc72))
* **ci:** satisfy rust 1.100 clippy, update actions/deps, and group gpu dependabot ([#7](https://github.com/AraneaDev/daedalus/issues/7)) ([9ae06c9](https://github.com/AraneaDev/daedalus/commit/9ae06c9002228a6cbb2a72a512192380306ee3ec))
* **ci:** use simple release-please strategy with Cargo workspace version ([8fc5d16](https://github.com/AraneaDev/daedalus/commit/8fc5d16ed448247a005ae2e72c1f0a39cb5d459e))
* **daedalusd:** check systemd unit liveness during teardown and silence probes ([3b0889f](https://github.com/AraneaDev/daedalus/commit/3b0889f219ae9cd889f42138bc55411f650dc21f))
* **daedalusd:** offload PTY writes, handle close/exit races, and add registry tests ([e958ea5](https://github.com/AraneaDev/daedalus/commit/e958ea55966ff6da6ae15c52f97eaacad31121de))
* **daedalusd:** preserve ResyncRequired under backpressure and guard socket parent chmod ([ab2edee](https://github.com/AraneaDev/daedalus/commit/ab2edee22aeec701fd19213459399941a0576176))
* **ui:** address phase 2 final code review findings ([15f8202](https://github.com/AraneaDev/daedalus/commit/15f82025d7324b0454bf213b3472b8b286c78058))
* **ui:** prevent RpcConnection disconnect deadlock and retry failed session init ([a6784ea](https://github.com/AraneaDev/daedalus/commit/a6784eac59bb756193bcc1f0539cf99f8a5c0624))
* **vt:** conform restored main screen dimensions after alt-screen resize ([2b85912](https://github.com/AraneaDev/daedalus/commit/2b85912d14655c4da8e18588fb497e4d075cc0c6))
* **vt:** pass bindgen include paths and clarify GhosttyVt doc comment ([84e97a3](https://github.com/AraneaDev/daedalus/commit/84e97a3db981f1263af9f532a13bd21e1191d148))


### Chores

* **release:** prepare initial 0.0.1 release ([bf5fcbb](https://github.com/AraneaDev/daedalus/commit/bf5fcbb4c25c8ee03302ff04b4e9a25449916ae7))
