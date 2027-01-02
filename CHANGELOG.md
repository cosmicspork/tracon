# Changelog

## [0.83.0](https://github.com/cosmicspork/tracon/compare/v0.82.0...v0.83.0) (2027-01-02)


### ⚠ BREAKING CHANGES

* **work:** Tasks leave the node for Workboard; the work_* tools, work/* and events/subscribe plugin methods, [work] keys and tracon work commands (except export) are gone ([#1712](https://github.com/cosmicspork/tracon/issues/1712))
* **docs:** stored documents no longer replicate between nodes, so each node exports only what it holds; tracon gc --documents removes them ([#1708](https://github.com/cosmicspork/tracon/issues/1708))
* **docs:** documents move to share; the doc_* tools, the Documents screens, the [docs] export and kind keys and every tracon doc command but export are gone ([#1707](https://github.com/cosmicspork/tracon/issues/1707))

### Features

* **docs:** documents move to share; the doc_* tools, the Documents screens, the [docs] export and kind keys and every tracon doc command but export are gone ([#1707](https://github.com/cosmicspork/tracon/issues/1707)) ([80c5aa1](https://github.com/cosmicspork/tracon/commit/80c5aa17f006b318335ae2898ce7ce191e332fb2))
* **docs:** stored documents no longer replicate between nodes, so each node exports only what it holds; tracon gc --documents removes them ([#1708](https://github.com/cosmicspork/tracon/issues/1708)) ([2200194](https://github.com/cosmicspork/tracon/commit/220019469cd3449467b645c59a527671f01ca0cb))
* **mcp:** cards for a configured MCP server's tools show its preview of the call when its entry sets `preview` ([#1705](https://github.com/cosmicspork/tracon/issues/1705)) ([fa5f887](https://github.com/cosmicspork/tracon/commit/fa5f8877046da4c9fb1b484a1f9b32844560e7c1))
* **policy:** a configured MCP server's read-only tools run unasked when its entry sets `trust_read_hints` ([#1704](https://github.com/cosmicspork/tracon/issues/1704)) ([cb81fef](https://github.com/cosmicspork/tracon/commit/cb81fef905cd782e499083cb210cc526489bb082))
* **work:** Tasks leave the node for Workboard; the work_* tools, work/* and events/subscribe plugin methods, [work] keys and tracon work commands (except export) are gone ([#1712](https://github.com/cosmicspork/tracon/issues/1712)) ([f223997](https://github.com/cosmicspork/tracon/commit/f223997127f9dd6370828f85904d9f1ba5c213e8))


### Bug Fixes

* **review:** a direct push is not said to be rejected by a ruleset its credential bypasses ([#1713](https://github.com/cosmicspork/tracon/issues/1713)) ([20cd1cb](https://github.com/cosmicspork/tracon/commit/20cd1cbd8bc244ac9a500bc26ecda725ed7f9a3e))
* **spa:** show a long session's transcript from its latest turns, with "show earlier" above ([#1710](https://github.com/cosmicspork/tracon/issues/1710)) ([5e550bf](https://github.com/cosmicspork/tracon/commit/5e550bfd0c87d5ff3176579688420b8ce63604eb))

## [0.82.0](https://github.com/cosmicspork/tracon/compare/v0.81.0...v0.82.0) (2026-12-28)


### Features

* **mcp:** an MCP server entry can send several credential headers ([#1699](https://github.com/cosmicspork/tracon/issues/1699)) ([2d3076c](https://github.com/cosmicspork/tracon/commit/2d3076cd91a9541463ae444223814bfbfbb5dd83))


### Bug Fixes

* **desktop:** compile the macOS app again ([#1700](https://github.com/cosmicspork/tracon/issues/1700)) ([89f614a](https://github.com/cosmicspork/tracon/commit/89f614acd115bfa8f4e392482ec34e11591fa122))

## [0.81.0](https://github.com/cosmicspork/tracon/compare/v0.80.0...v0.81.0) (2026-12-25)


### ⚠ BREAKING CHANGES

* **runtime:** `[runtime.sprites] dial = "out"` is refused and the sandbox relay is gone; the node always connects in ([#1698](https://github.com/cosmicspork/tracon/issues/1698))
* **mesh:** the standalone tracon-hub, its image, `mesh init --hub` and `channel share --hub` are gone; a node is the mesh's home ([#1697](https://github.com/cosmicspork/tracon/issues/1697))
* **session:** `session archive-legacy` and `session reopen` are gone, and `[harness] id = "omp"` or `"opencode"` is refused ([#1695](https://github.com/cosmicspork/tracon/issues/1695))
* **placement:** client = true is refused at load; use require route and dns ([#1647](https://github.com/cosmicspork/tracon/issues/1647))
* **config:** a runtime is a [runtime.<name>] table with a driver; [runtime] kind is refused and no runtime is chosen from the host ([#1636](https://github.com/cosmicspork/tracon/issues/1636))
* **node:** DigitalOcean sandboxes and their templates are removed; [digitalocean] and [placement] digitalocean are ignored ([#1627](https://github.com/cosmicspork/tracon/issues/1627))

### Features

* **cli:** `tracon session download` writes a session's files as a zip ([#1692](https://github.com/cosmicspork/tracon/issues/1692)) ([0fa022e](https://github.com/cosmicspork/tracon/commit/0fa022e9f935103213dcffe76aa338c0d907316c))
* **cli:** add `tracon update` for standalone node installs ([#1625](https://github.com/cosmicspork/tracon/issues/1625)) ([82ecc45](https://github.com/cosmicspork/tracon/commit/82ecc457b959e1ad9824f8c519533227317ee9a5))
* **config:** a runtime is a [runtime.&lt;name&gt;] table with a driver; [runtime] kind is refused and no runtime is chosen from the host ([#1636](https://github.com/cosmicspork/tracon/issues/1636)) ([6866c65](https://github.com/cosmicspork/tracon/commit/6866c6554c661d1e95e55525f4e5af459d538a22))
* **desktop:** show the waiting count on the Dock, the tray, the KDE taskbar, the browser tab and the installed web app ([#1639](https://github.com/cosmicspork/tracon/issues/1639)) ([b66cc89](https://github.com/cosmicspork/tracon/commit/b66cc899c79c3581d25a2a50d70859fb0865aa0b))
* **memory:** index project and channel memories at session start and ask agents to retain ([#1668](https://github.com/cosmicspork/tracon/issues/1668)) ([909a267](https://github.com/cosmicspork/tracon/commit/909a267c19d0fae8fa28eef4402bb6c543fdcafa))
* **mesh:** a hub member the signed node list leaves out raises a card showing the evidence for it, answerable from any node ([#1664](https://github.com/cosmicspork/tracon/issues/1664)) ([47b45b6](https://github.com/cosmicspork/tracon/commit/47b45b6cc82a2ff5e6b502b56b889b86a254709d))
* **mesh:** a joining node's answer to an invitation, and a window waiting on a device approval, are cards on every node ([#1666](https://github.com/cosmicspork/tracon/issues/1666)) ([ea4b3eb](https://github.com/cosmicspork/tracon/commit/ea4b3eb112f67220ae7ad167cbce5e7d26277f7f))
* **mesh:** the standalone tracon-hub, its image, `mesh init --hub` and `channel share --hub` are gone; a node is the mesh's home ([#1697](https://github.com/cosmicspork/tracon/issues/1697)) ([b37a9da](https://github.com/cosmicspork/tracon/commit/b37a9da7e77954ff1fc7f00344374e81097010bf))
* **node:** a runtime with no image builder runs build steps in a sandbox ([#1640](https://github.com/cosmicspork/tracon/issues/1640)) ([a6af402](https://github.com/cosmicspork/tracon/commit/a6af4022fafc77670806f124bb2b620de6807dee))
* **node:** DigitalOcean sandboxes and their templates are removed; [digitalocean] and [placement] digitalocean are ignored ([#1627](https://github.com/cosmicspork/tracon/issues/1627)) ([52c195d](https://github.com/cosmicspork/tracon/commit/52c195d89c7922bc7d46426b9da0ae2959b6d1ea))
* **placement:** a node may declare several runtimes, tried in the order [placement] order gives ([#1643](https://github.com/cosmicspork/tracon/issues/1643)) ([b21c06d](https://github.com/cosmicspork/tracon/commit/b21c06dc5e9ca398c31071577368ea055d90e876))
* **policy:** a pending policy pin offer is a card on the member, accepted with its own passkey from any device ([#1663](https://github.com/cosmicspork/tracon/issues/1663)) ([8f2e921](https://github.com/cosmicspork/tracon/commit/8f2e9217ca858dc599b96423d1d26e0b94f5ebb3))
* **providers:** add a local model server from Settings, in Labs ([#1676](https://github.com/cosmicspork/tracon/issues/1676)) ([110a278](https://github.com/cosmicspork/tracon/commit/110a2785d6c9339753d9a0b62cb531e86a88a948))
* **providers:** offer a local server's model for a channel's search, in Labs ([#1687](https://github.com/cosmicspork/tracon/issues/1687)) ([045ee6c](https://github.com/cosmicspork/tracon/commit/045ee6c663953501aa4216672bddb6086035bae0))
* **remote:** an MCP server can be offered to remote agents, per server ([#1693](https://github.com/cosmicspork/tracon/issues/1693)) ([3f750dd](https://github.com/cosmicspork/tracon/commit/3f750dd5551b30cce7751529538e728ee76caaef))
* **runtime:** `[runtime.sprites] dial = "out"` is refused and the sandbox relay is gone; the node always connects in ([#1698](https://github.com/cosmicspork/tracon/issues/1698)) ([8ab73c4](https://github.com/cosmicspork/tracon/commit/8ab73c4ac2ea776a33921452098f41c60ce25576))
* **runtime:** Fly Sprites as a runtime ([runtime.sprites]) ([#1645](https://github.com/cosmicspork/tracon/issues/1645)) ([a5113dc](https://github.com/cosmicspork/tracon/commit/a5113dcdcde35884930063542aa4af0263911c81))
* **runtime:** the node dials into its sprites, which then reach nothing ([runtime.sprites] dial) ([#1651](https://github.com/cosmicspork/tracon/issues/1651)) ([e2c2dc0](https://github.com/cosmicspork/tracon/commit/e2c2dc068b6ab7eb38cf6b27a5f99a176f803eeb))
* **sandbox:** a node's own build steps make a tools image every repository starts from ([#1642](https://github.com/cosmicspork/tracon/issues/1642)) ([e77267c](https://github.com/cosmicspork/tracon/commit/e77267c988549fd16601c258862bcfdfc8497f48))
* **sandbox:** a stdio relay and connections opened by any command ([#1644](https://github.com/cosmicspork/tracon/issues/1644)) ([45c960d](https://github.com/cosmicspork/tracon/commit/45c960d666d2cec2c7808bde8d191148daf72bf7))
* **search:** each channel picks its embedding model, in Labs, and embedding calls are held to their channel ([#1678](https://github.com/cosmicspork/tracon/issues/1678)) ([670f337](https://github.com/cosmicspork/tracon/commit/670f337d1e42818d26e997fe741dd96b787df688))
* **session:** `session archive-legacy` and `session reopen` are gone, and `[harness] id = "omp"` or `"opencode"` is refused ([#1695](https://github.com/cosmicspork/tracon/issues/1695)) ([6fe91a8](https://github.com/cosmicspork/tracon/commit/6fe91a8a2d67251e14c808febfe37b4dc20a5713))
* **session:** a plan travels with the session, not a task or a document ([#1675](https://github.com/cosmicspork/tracon/issues/1675)) ([e8e7d21](https://github.com/cosmicspork/tracon/commit/e8e7d213fc8eef27d7db309233678e1610d8e28d))
* **session:** a waiting session's sandbox is paused where its runtime can, and released after an hour or when the node needs the room ([#1641](https://github.com/cosmicspork/tracon/issues/1641)) ([a9802f9](https://github.com/cosmicspork/tracon/commit/a9802f979056282209ce565bc0a30e37aad33dd4))
* **settings:** Labs, new features behind a flag in Settings › Everywhere, the same on every node ([#1669](https://github.com/cosmicspork/tracon/issues/1669)) ([1e58d24](https://github.com/cosmicspork/tracon/commit/1e58d24cedbe5d74b5362227721e05cb01b2f31e))
* **ui:** app links in the navigation, and a link that fills in a new session (Labs) ([#1696](https://github.com/cosmicspork/tracon/issues/1696)) ([d38c58a](https://github.com/cosmicspork/tracon/commit/d38c58ae801b2d4bb417a5f0b785f2e16ec8f0b4))
* **work:** a merged change ends its session, and `tracon work export` prints the ledger as JSONL ([#1694](https://github.com/cosmicspork/tracon/issues/1694)) ([1c1ce40](https://github.com/cosmicspork/tracon/commit/1c1ce40522d4224ecb693f14c66fb44be1461905))


### Bug Fixes

* **mesh:** channel records waiting for the operator key are a card on Home with a push ([#1662](https://github.com/cosmicspork/tracon/issues/1662)) ([678c537](https://github.com/cosmicspork/tracon/commit/678c53788c168071c30d5c33abf32cb8e422f53c))
* **runtime:** a sprite's harness reaches the node's gateway directly ([#1648](https://github.com/cosmicspork/tracon/issues/1648)) ([c55550d](https://github.com/cosmicspork/tracon/commit/c55550dfc88addc6757a9605ac8e583ce2a859a4))
* **runtime:** Sprites report the image they run and an unverified route through a hub's shared addresses ([#1649](https://github.com/cosmicspork/tracon/issues/1649)) ([6798fa5](https://github.com/cosmicspork/tracon/commit/6798fa5900f0f9aecd9aa82c219f61220eab7990))
* **sandbox:** a listening supervisor takes the node's next connection at once and is not ended by a stranger on its socket ([#1650](https://github.com/cosmicspork/tracon/issues/1650)) ([519efe6](https://github.com/cosmicspork/tracon/commit/519efe68e53374abfb15e8a094fa4a35a51bb585))
* **sandbox:** command openers hide split and encoded secrets, and a connect attempt ends within its limit ([#1646](https://github.com/cosmicspork/tracon/issues/1646)) ([e3fe719](https://github.com/cosmicspork/tracon/commit/e3fe7196ccc48853c0b0ef8ce87ae3cecbbf5fc3))
* **search:** weigh keyword and vector matches equally and never cross a memory tier ([#1677](https://github.com/cosmicspork/tracon/issues/1677)) ([5a40c9d](https://github.com/cosmicspork/tracon/commit/5a40c9df5f35cdca57178aff82ef8efc0fae9fc1))
* **session:** a session the node pauses for the operator is pushed once and counted as waiting on you ([#1660](https://github.com/cosmicspork/tracon/issues/1660)) ([027bd6d](https://github.com/cosmicspork/tracon/commit/027bd6d43b3abde691c91abf8c9af3a51774be79))
* **transfers:** a staged session package waits on Home with a push, not only in the Import panel ([#1661](https://github.com/cosmicspork/tracon/issues/1661)) ([44756b8](https://github.com/cosmicspork/tracon/commit/44756b828378402c42b8a4291c6a1ef7eaff7b5a))


### Performance Improvements

* **runtime:** a dial-in sprite fetches this release's bundle itself before it is closed off ([#1652](https://github.com/cosmicspork/tracon/issues/1652)) ([72475bb](https://github.com/cosmicspork/tracon/commit/72475bb7e0ab1380ad88d88d06c7d8c05781a603))


### Code Refactoring

* **placement:** client = true is refused at load; use require route and dns ([#1647](https://github.com/cosmicspork/tracon/issues/1647)) ([7fd7a6c](https://github.com/cosmicspork/tracon/commit/7fd7a6cf2879b3a9c4f5139a6359adb0404dac02))

## [0.80.0](https://github.com/cosmicspork/tracon/compare/v0.79.0...v0.80.0) (2026-12-17)


### ⚠ BREAKING CHANGES

* **plugin:** a call sent to a replicated plugin's owner is no longer carded on the calling node; a credentialed plugin can run on one node ([#1623](https://github.com/cosmicspork/tracon/issues/1623))

### Features

* **github:** run_rerun re-runs every job of a run with jobs: "all" ([#1620](https://github.com/cosmicspork/tracon/issues/1620)) ([aba8fe5](https://github.com/cosmicspork/tracon/commit/aba8fe560557a4a1201177b045676e8dee7e2432))
* **plugin:** a call sent to a replicated plugin's owner is no longer carded on the calling node; a credentialed plugin can run on one node ([#1623](https://github.com/cosmicspork/tracon/issues/1623)) ([6b5614b](https://github.com/cosmicspork/tracon/commit/6b5614bc56ece51b2cf6aed9b8be34f47029a66f))
* **spa:** show a publication's steps in a pop-over on the Approve button ([#1616](https://github.com/cosmicspork/tracon/issues/1616)) ([2dad5b3](https://github.com/cosmicspork/tracon/commit/2dad5b31b73f1f15cb8d6e87e1c1265ca924c226))
* **ui:** show the shape of a screen while it loads, not a line of text ([#1618](https://github.com/cosmicspork/tracon/issues/1618)) ([1beac06](https://github.com/cosmicspork/tracon/commit/1beac06dcf7a3e71bdb302fc416c6a79072de6c7))


### Bug Fixes

* **cli:** credential commands act on and name the node --node names ([#1622](https://github.com/cosmicspork/tracon/issues/1622)) ([2901339](https://github.com/cosmicspork/tracon/commit/2901339a484d17b70311790d08259a40cc425825))
* **mcp:** a null given for a required nullable argument is a value, not a missing one ([#1621](https://github.com/cosmicspork/tracon/issues/1621)) ([1c3cec3](https://github.com/cosmicspork/tracon/commit/1c3cec3bc6f5bef0c7356e17ff1ea2c79764dd6e))
* **spa:** allowing a peer's card follows its run on the owner instead of ending on "no such approval" ([#1619](https://github.com/cosmicspork/tracon/issues/1619)) ([03ee0a0](https://github.com/cosmicspork/tracon/commit/03ee0a0072a39af682e6985c88455d856af96c11))
* **ui:** repair what the 0.79 screen audit found broken ([#1607](https://github.com/cosmicspork/tracon/issues/1607)) ([17c5507](https://github.com/cosmicspork/tracon/commit/17c5507c9aa4e2cd7191810644ca962f7879a236))
* **ui:** set identifiers in mono and the sentences around them in sans ([#1611](https://github.com/cosmicspork/tracon/issues/1611)) ([0cf2e08](https://github.com/cosmicspork/tracon/commit/0cf2e086f344c0c834154911bd2e03cca3b806c8))
* **ui:** settle five audit follow-ups on the task page, summary, outline and settings ([#1608](https://github.com/cosmicspork/tracon/issues/1608)) ([fd6ccd7](https://github.com/cosmicspork/tracon/commit/fd6ccd730bdf3a0d8b7374337cf45e96e8399a34))


### Performance Improvements

* **review:** open the review page without waiting on the forge ([#1615](https://github.com/cosmicspork/tracon/issues/1615)) ([41ffe81](https://github.com/cosmicspork/tracon/commit/41ffe8149df947973251bbe2ece1a008fec914fa))
* **spa:** show this node's own questions and issue drafts without waiting on peers ([#1614](https://github.com/cosmicspork/tracon/issues/1614)) ([538545f](https://github.com/cosmicspork/tracon/commit/538545f702a93fb4542f90dc3cb741ad4fe22966))

## [0.79.0](https://github.com/cosmicspork/tracon/compare/v0.78.0...v0.79.0) (2026-12-16)


### ⚠ BREAKING CHANGES

* **work:** work_update's acceptance argument and the acceptance result field are removed; a task closes when its change merges ([#1602](https://github.com/cosmicspork/tracon/issues/1602))
* **review:** show_work needs paths and a pull request body over 1,500 characters is refused; the operator's account goes in submit_review's note ([#1601](https://github.com/cosmicspork/tracon/issues/1601))
* **runtime:** [runtime.apple] and [runtime.podman] reserve_memory is ignored; sandboxes there start without a memory check ([#1598](https://github.com/cosmicspork/tracon/issues/1598))

### Features

* **review:** show_work needs paths and a pull request body over 1,500 characters is refused; the operator's account goes in submit_review's note ([#1601](https://github.com/cosmicspork/tracon/issues/1601)) ([6a21e8f](https://github.com/cosmicspork/tracon/commit/6a21e8f037884716918bfe01ef7fe087bcbb6c80))
* **sandbox:** ship Rodney in the base image so a session can drive the browser service ([#1594](https://github.com/cosmicspork/tracon/issues/1594)) ([a0d87f1](https://github.com/cosmicspork/tracon/commit/a0d87f1bb546fcbb273f3ed10c94eae3bee9ee91))
* **settings:** an in-page section index for the Nodes tab ([#1597](https://github.com/cosmicspork/tracon/issues/1597)) ([93829ae](https://github.com/cosmicspork/tracon/commit/93829aeea27dc0371c6c3062d05f6dc814d7a21f))
* **work:** work_update's acceptance argument and the acceptance result field are removed; a task closes when its change merges ([#1602](https://github.com/cosmicspork/tracon/issues/1602)) ([496b96e](https://github.com/cosmicspork/tracon/commit/496b96e00bb0642004e6a2cff5c77db952d14b37))


### Bug Fixes

* **composer:** keep the Start button's label as the action while it is disabled ([#1590](https://github.com/cosmicspork/tracon/issues/1590)) ([35b306d](https://github.com/cosmicspork/tracon/commit/35b306d02d9529f6cd2bf402743f173f69ab39a7))
* **harness:** use the sandbox filesystem boundary for native file tools ([#1593](https://github.com/cosmicspork/tracon/issues/1593)) ([a1c1991](https://github.com/cosmicspork/tracon/commit/a1c1991ec8485d5a99a89daff03bcf5c542a09a2))
* **review:** say when submit_review's message goes unused under commits = keep ([#1592](https://github.com/cosmicspork/tracon/issues/1592)) ([8606fe7](https://github.com/cosmicspork/tracon/commit/8606fe7a6d564e24f08a2efb86a57f3f1884c173))
* **runtime:** [runtime.apple] and [runtime.podman] reserve_memory is ignored; sandboxes there start without a memory check ([#1598](https://github.com/cosmicspork/tracon/issues/1598)) ([6bf3e57](https://github.com/cosmicspork/tracon/commit/6bf3e576dda10208db4237cb99ed7acce9d5f7c0))
* **runtime:** admit Apple and Podman sessions by their own memory and a live reserve ([#1570](https://github.com/cosmicspork/tracon/issues/1570)) ([8e5cd86](https://github.com/cosmicspork/tracon/commit/8e5cd8680b9a81b14bc3d7b66ce748b955bf5f8b))
* **settings:** show a card's scope only where it differs from the page's ([#1588](https://github.com/cosmicspork/tracon/issues/1588)) ([5bc5a55](https://github.com/cosmicspork/tracon/commit/5bc5a55b3d44ed6c764c3d82a25acd2abbe2b184))
* **ui:** copy a record's name, not its id, and let issue and question ids take names ([#1600](https://github.com/cosmicspork/tracon/issues/1600)) ([4b34998](https://github.com/cosmicspork/tracon/commit/4b34998a3dbdab210b4b481ead4cae60774d9400))
* **ui:** cut section-header hints that narrate sort order or how the screen works ([#1587](https://github.com/cosmicspork/tracon/issues/1587)) ([b971831](https://github.com/cosmicspork/tracon/commit/b9718317db47a2949731ab1f7a6546edb6ca0f39))
* **ui:** drop eyebrows and uppercase monospace labels ([#1596](https://github.com/cosmicspork/tracon/issues/1596)) ([fe57056](https://github.com/cosmicspork/tracon/commit/fe570562e951baa80e5613efc7b278a33d4eeb96))
* **ui:** rewrite copy that explains internals instead of what to do ([#1591](https://github.com/cosmicspork/tracon/issues/1591)) ([ee31f25](https://github.com/cosmicspork/tracon/commit/ee31f256f8521508f74d529469a4d3fd46b215f2))
* **ui:** set sentences in the sans face, not monospace ([#1599](https://github.com/cosmicspork/tracon/issues/1599)) ([2d8f0a0](https://github.com/cosmicspork/tracon/commit/2d8f0a01c821f06dd08d6ffb8d11ff3919083b81))
* **ui:** stop marking normal, lasting states with status lights ([#1589](https://github.com/cosmicspork/tracon/issues/1589)) ([2db4fcb](https://github.com/cosmicspork/tracon/commit/2db4fcb1d80ec4815b71e8d55986771c5e3d5f91))

## [0.78.0](https://github.com/cosmicspork/tracon/compare/v0.77.0...v0.78.0) (2026-12-15)


### Features

* **runtime:** add [runtime] local_sessions to turn off the node's own runtime ([#1560](https://github.com/cosmicspork/tracon/issues/1560)) ([d375771](https://github.com/cosmicspork/tracon/commit/d37577151f359af2e8068aa528dea282496650af))


### Bug Fixes

* **boundary:** fetch the bundle once per setup attempt and stop retrying a full disk ([#1558](https://github.com/cosmicspork/tracon/issues/1558)) ([9e44ca9](https://github.com/cosmicspork/tracon/commit/9e44ca980861bb8635fcb61cee52f6cc3c3c16e8))
* **boundary:** suggest a remedy that fits the node's runtime and error ([#1559](https://github.com/cosmicspork/tracon/issues/1559)) ([28cff9d](https://github.com/cosmicspork/tracon/commit/28cff9d7f048dc838bfe4a224747aef1ce571297))
* **bundle:** remove an old bundle's served tar along with it ([#1557](https://github.com/cosmicspork/tracon/issues/1557)) ([456a065](https://github.com/cosmicspork/tracon/commit/456a065b6d49e8a8d442c25b4cbfc135fe174fb2))
* **bundle:** remove old harness bundles before fetching the new one ([#1556](https://github.com/cosmicspork/tracon/issues/1556)) ([525cdfb](https://github.com/cosmicspork/tracon/commit/525cdfbc64e0bde0b1e7ce8e85946a6f7aa8ba57))
* **providers:** leave out the Codex reasoning levels the API refuses as an effort ([#1567](https://github.com/cosmicspork/tracon/issues/1567)) ([b54970a](https://github.com/cosmicspork/tracon/commit/b54970a94555cb0a529cc407e578647f0b28fc21))
* **providers:** list the Codex models the backend withholds from an old client version ([#1566](https://github.com/cosmicspork/tracon/issues/1566)) ([40c1535](https://github.com/cosmicspork/tracon/commit/40c153536ca2745ae69b8df628fedc120ca76cd6))
* **remote:** listen on 7427 by default, clear of the Kubernetes sandbox port ([#1564](https://github.com/cosmicspork/tracon/issues/1564)) ([109cf60](https://github.com/cosmicspork/tracon/commit/109cf60dd3d21e2357676dde2140772691ffa9f5))
* **remote:** print a PKCS[#8](https://github.com/cosmicspork/tracon/issues/8) key and a ttl agentgateway's token fits under ([#1563](https://github.com/cosmicspork/tracon/issues/1563)) ([99a963e](https://github.com/cosmicspork/tracon/commit/99a963e906fcacd616d87cda0443ecec6a8fc54e))
* **spa:** stop the review diff jumping when the monospace font has tall rows ([#1561](https://github.com/cosmicspork/tracon/issues/1561)) ([e36d082](https://github.com/cosmicspork/tracon/commit/e36d082ef6f96f68e0b0d28288bba5076e80b001))

## [0.77.0](https://github.com/cosmicspork/tracon/compare/v0.76.0...v0.77.0) (2026-12-14)


### Features

* **remote:** agents behind agentgateway get their own door, a gateway-signed identity and content tools ([#1553](https://github.com/cosmicspork/tracon/issues/1553)) ([5d2d525](https://github.com/cosmicspork/tracon/commit/5d2d525a37d41861fbee18b23491151d5bf76e03))

## [0.76.0](https://github.com/cosmicspork/tracon/compare/v0.75.0...v0.76.0) (2026-12-14)


### Features

* **sessions:** fold each thought under its header and ask for detailed reasoning summaries ([#1546](https://github.com/cosmicspork/tracon/issues/1546)) ([c8ee04c](https://github.com/cosmicspork/tracon/commit/c8ee04c7cb976f1e1e043e4e9d70e56f9f15742c))


### Bug Fixes

* **providers:** renew a subscription token the provider refuses before its expiry ([#1544](https://github.com/cosmicspork/tracon/issues/1544)) ([ade5aa3](https://github.com/cosmicspork/tracon/commit/ade5aa3ac353039b4275a519f1573e9a254bc916))

## [0.75.0](https://github.com/cosmicspork/tracon/compare/v0.74.2...v0.75.0) (2026-12-12)


### Features

* **harness:** tracon-agent reopens its own conversation ([#1537](https://github.com/cosmicspork/tracon/issues/1537)) ([fb53310](https://github.com/cosmicspork/tracon/commit/fb5331090f6482498dda79cb2e5f003fb60a2a18))
* **models:** keep a model list per sign-in and offer each channel its own ([#1541](https://github.com/cosmicspork/tracon/issues/1541)) ([382b663](https://github.com/cosmicspork/tracon/commit/382b6638d72c8ac991db8393e0739f853c1cc534))
* **session:** hand a local continuation what its session left ([#1538](https://github.com/cosmicspork/tracon/issues/1538)) ([f59528d](https://github.com/cosmicspork/tracon/commit/f59528d607ab4797a86a58f3a4a80184c4dca34b))
* **session:** reopen a session in place when its work carries on unchanged ([#1539](https://github.com/cosmicspork/tracon/issues/1539)) ([55da9ac](https://github.com/cosmicspork/tracon/commit/55da9ac1953b57f20e7cb062bf314c303243e6cf))
* **transfers:** carry the handoff bundle across nodes for moves and forks ([#1540](https://github.com/cosmicspork/tracon/issues/1540)) ([262a3d8](https://github.com/cosmicspork/tracon/commit/262a3d8f513e1e036cbef832f5a1a62d42607284))


### Bug Fixes

* **providers:** models = [] declares none, and declared models can be removed ([#1534](https://github.com/cosmicspork/tracon/issues/1534)) ([bfa1a4e](https://github.com/cosmicspork/tracon/commit/bfa1a4ea5068b3a762df60d84ef3d470a21ef0d9))
* **release:** carry the untouched static node in the AppImage ([#1521](https://github.com/cosmicspork/tracon/issues/1521)) ([89d5c34](https://github.com/cosmicspork/tracon/commit/89d5c3448d09987e5526fd191bf8d2e4e8a2c9a1))
* **session:** end a suspended session once its changes land, and offer End on it ([#1535](https://github.com/cosmicspork/tracon/issues/1535)) ([a3191c4](https://github.com/cosmicspork/tracon/commit/a3191c42100c1c1bc68b91ba811eccf8c8c69384))
* **session:** sending the workspace into the sandbox no longer counts against the startup timeout ([#1536](https://github.com/cosmicspork/tracon/issues/1536)) ([843da93](https://github.com/cosmicspork/tracon/commit/843da933c16730915125ed86c8bd00f7211c76bc))
* **setup:** a trial's memory sizes its preparation and checks ([#1533](https://github.com/cosmicspork/tracon/issues/1533)) ([9377a11](https://github.com/cosmicspork/tracon/commit/9377a11840c78cdfdcf15d5c07ba230ff90ec7e4))

## [0.74.2](https://github.com/cosmicspork/tracon/compare/v0.74.1...v0.74.2) (2026-12-11)


### Bug Fixes

* **apple:** load a configured snapshot under its own name ([#1520](https://github.com/cosmicspork/tracon/issues/1520)) ([c64919f](https://github.com/cosmicspork/tracon/commit/c64919f86dbb2784f36fc5aebb1358bbab1c4a02))
* **apple:** skip the root entry when configuring a saved snapshot ([#1516](https://github.com/cosmicspork/tracon/issues/1516)) ([5902519](https://github.com/cosmicspork/tracon/commit/590251957255af653485b2767cc0ce01aa37a29f))
* **session:** a crew message or wait is not asked, and session_status names open permissions ([#1518](https://github.com/cosmicspork/tracon/issues/1518)) ([a8fb6c7](https://github.com/cosmicspork/tracon/commit/a8fb6c759aae8e9d6ffddd6c8c2684bfd278a266))
* **session:** session_start refuses a bare owner/name before the card ([#1519](https://github.com/cosmicspork/tracon/issues/1519)) ([4fc2528](https://github.com/cosmicspork/tracon/commit/4fc2528c85bd4b29fc84d2ac4b46b234a6faecd6))

## [0.74.1](https://github.com/cosmicspork/tracon/compare/v0.74.0...v0.74.1) (2026-12-10)


### Bug Fixes

* **apple:** save snapshots and repo images through the shared container CLI ([#1513](https://github.com/cosmicspork/tracon/issues/1513)) ([030dce0](https://github.com/cosmicspork/tracon/commit/030dce0e181bd085f3d08265c32a8bee4c111bf2))

## [0.74.0](https://github.com/cosmicspork/tracon/compare/v0.73.0...v0.74.0) (2026-12-10)


### ⚠ BREAKING CHANGES

* **provider_cli:** full output to a file, node-supplied credentials, fixed args and deny_args; output is no longer scrubbed of secret-looking lines ([#1508](https://github.com/cosmicspork/tracon/issues/1508))

### Features

* **gc:** configure Apple snapshots without the builder, and list and reclaim the builder's cache ([#1503](https://github.com/cosmicspork/tracon/issues/1503)) ([14ff437](https://github.com/cosmicspork/tracon/commit/14ff43796bbea80e6bf0712beae0037e646ae783))
* **gc:** sweep local DigitalOcean template sources and clean up after failed Podman builds ([#1504](https://github.com/cosmicspork/tracon/issues/1504)) ([520f74a](https://github.com/cosmicspork/tracon/commit/520f74aa96129824191a5302de3e5a50ac6b6adb))
* **mcp:** serve MCP 2026-07-28 beside the handshake revisions ([#1502](https://github.com/cosmicspork/tracon/issues/1502)) ([35134ae](https://github.com/cosmicspork/tracon/commit/35134ae733f7984fc6872ecbec3c9880675b66ec))
* **mcp:** stdio MCP servers the node starts and supervises (`command` beside `url`) ([#1509](https://github.com/cosmicspork/tracon/issues/1509)) ([2be1a8f](https://github.com/cosmicspork/tracon/commit/2be1a8f300cb219d3be748a58040932244580f53))
* **provider_cli:** full output to a file, node-supplied credentials, fixed args and deny_args; output is no longer scrubbed of secret-looking lines ([#1508](https://github.com/cosmicspork/tracon/issues/1508)) ([a6e71ff](https://github.com/cosmicspork/tracon/commit/a6e71ff481a682dd9b821aa64effb975ef02af3d))


### Bug Fixes

* **mcp:** answer notifications with 202 and keep Streamable HTTP's transport rules ([#1500](https://github.com/cosmicspork/tracon/issues/1500)) ([6f2890c](https://github.com/cosmicspork/tracon/commit/6f2890c5466e3f79a3d9728fe29e408ff92f64ac))
* **spa:** keep every screen inside a phone's width ([#1510](https://github.com/cosmicspork/tracon/issues/1510)) ([5621bab](https://github.com/cosmicspork/tracon/commit/5621bab42208866ec3443152a877df87eba26706))

## [0.73.0](https://github.com/cosmicspork/tracon/compare/v0.72.0...v0.73.0) (2026-12-10)


### Features

* **setup:** suggest a repository's memory figure from what a trial's checks used ([#1498](https://github.com/cosmicspork/tracon/issues/1498)) ([52bd305](https://github.com/cosmicspork/tracon/commit/52bd3051bc06e8c9d64419c3af535ade9f92edb3))


### Bug Fixes

* **build:** bring Cargo.lock up to the 0.72.0 workspace crates ([#1496](https://github.com/cosmicspork/tracon/issues/1496)) ([e4ef473](https://github.com/cosmicspork/tracon/commit/e4ef473878626ce728f42bc777425e20d773876b))

## [0.72.0](https://github.com/cosmicspork/tracon/compare/v0.71.1...v0.72.0) (2026-12-09)


### Features

* **runtime:** size Apple and Podman sandboxes by a repository's own memory figure ([#1479](https://github.com/cosmicspork/tracon/issues/1479)) ([934b4c5](https://github.com/cosmicspork/tracon/commit/934b4c5aaa693a060c434525c71526d4506e50c6))
* **runtime:** size Kubernetes and DigitalOcean sandboxes by a repository's memory figure ([#1484](https://github.com/cosmicspork/tracon/issues/1484)) ([711c408](https://github.com/cosmicspork/tracon/commit/711c408f1ecb5c042c82887f4eadcc0a8b3f9b14))
* **spa:** Documents list and page on the shared parts ([#1485](https://github.com/cosmicspork/tracon/issues/1485)) ([b85184a](https://github.com/cosmicspork/tracon/commit/b85184a82072b476fc75e4d10517e909eec90e12))
* **spa:** Memories and the memory batch on the shared parts ([#1486](https://github.com/cosmicspork/tracon/issues/1486)) ([b047c23](https://github.com/cosmicspork/tracon/commit/b047c237d60dfa5a0720686969817b8245fe6b5b))
* **spa:** one DecisionCard for questions, permissions and issue drafts ([#1493](https://github.com/cosmicspork/tracon/issues/1493)) ([eac1391](https://github.com/cosmicspork/tracon/commit/eac1391c1edd9cc5937b84598c4c31d54dd2f543))
* **spa:** Review on the shared parts ([#1489](https://github.com/cosmicspork/tracon/issues/1489)) ([63207ec](https://github.com/cosmicspork/tracon/commit/63207ecc5407fb24f505e7242f3933bca87d401d))
* **spa:** Sessions list and session page on the shared parts ([#1488](https://github.com/cosmicspork/tracon/issues/1488)) ([19b6a07](https://github.com/cosmicspork/tracon/commit/19b6a077d2aaf18114d1e81c7dbf291a73bfbd4b))
* **spa:** Settings frame, Channels and Everywhere on the shared parts ([#1490](https://github.com/cosmicspork/tracon/issues/1490)) ([6145de8](https://github.com/cosmicspork/tracon/commit/6145de8c17e6743690e1bd686cb1325bd81830c7))
* **spa:** sign-in, approval, enrolment and setup gates on the shared parts ([#1492](https://github.com/cosmicspork/tracon/issues/1492)) ([7c2ea6f](https://github.com/cosmicspork/tracon/commit/7c2ea6f8f024acf6dd1a53feb4d1baddb4bb7be6))
* **spa:** Tasks list and Task page on the shared look ([#1483](https://github.com/cosmicspork/tracon/issues/1483)) ([f8b8c35](https://github.com/cosmicspork/tracon/commit/f8b8c359c6a740286edbafdedbd3b80f3939d9b5))
* **spa:** Usage on the shared parts ([#1487](https://github.com/cosmicspork/tracon/issues/1487)) ([15c5b7b](https://github.com/cosmicspork/tracon/commit/15c5b7b177b83a4578c7809d79d8f3804b7d19e5))
* **ui:** share the queue row, decision-page parts, Card and Help; add controls, page parts, a table and section nav ([#1482](https://github.com/cosmicspork/tracon/issues/1482)) ([4ed87f7](https://github.com/cosmicspork/tracon/commit/4ed87f7102b697004dfac6604f5e4fd3eacf81eb))


### Bug Fixes

* **mcp:** a wait_secs sent as a float or a string is that many seconds, not the whole cap ([#1474](https://github.com/cosmicspork/tracon/issues/1474)) ([b4e7fbd](https://github.com/cosmicspork/tracon/commit/b4e7fbd4858307080aeddd019da4001e5e84a492))
* **mesh:** a peer behind on its outbox says so in its hello, and its mirrored cards show they may be decided ([#1476](https://github.com/cosmicspork/tracon/issues/1476)) ([153d8b1](https://github.com/cosmicspork/tracon/commit/153d8b1ab66c5a0ba7b772647ef49e74d5d9c798))
* **review:** checks this node has no room for wait in line, and each revision's reviewer has its own workspace ([#1475](https://github.com/cosmicspork/tracon/issues/1475)) ([3ed3b4e](https://github.com/cosmicspork/tracon/commit/3ed3b4e20002449f3359f9ff0c8479718f8dfb82))
* **review:** review_status carries the reviewer's verdict with changes requested ([#1473](https://github.com/cosmicspork/tracon/issues/1473)) ([4c1670e](https://github.com/cosmicspork/tracon/commit/4c1670eb6f41dd74a290c04eaf80aa5fa8b8cc86))
* **spa:** a known peer's approval on Home is one line with Open, as this node's own ([#1472](https://github.com/cosmicspork/tracon/issues/1472)) ([159831a](https://github.com/cosmicspork/tracon/commit/159831a0b1aec02c2a562447e24327d343cb80db))

## [0.71.1](https://github.com/cosmicspork/tracon/compare/v0.71.0...v0.71.1) (2026-12-08)


### Bug Fixes

* **plugins:** name the page's origin in style-src so WebKit applies plugin stylesheets ([#1452](https://github.com/cosmicspork/tracon/issues/1452)) ([e78a2c4](https://github.com/cosmicspork/tracon/commit/e78a2c453083819a07763b9926e33c02bf323703))
* **spa:** a card whose node is out of reach says so in two words ([#1450](https://github.com/cosmicspork/tracon/issues/1450)) ([0d18aab](https://github.com/cosmicspork/tracon/commit/0d18aab9163089b245c823cc1e4c95bf3bc54e76))

## [0.71.0](https://github.com/cosmicspork/tracon/compare/v0.70.0...v0.71.0) (2026-12-08)


### Features

* **policy:** say when a call is asked only because the running policy predates the shipped one ([#1434](https://github.com/cosmicspork/tracon/issues/1434)) ([091fddb](https://github.com/cosmicspork/tracon/commit/091fddb9c7a0ed11171fe3dfb464a9d48b4911dc))
* **runtime:** hold Apple and Podman sandboxes to the machine's free memory ([#1440](https://github.com/cosmicspork/tracon/issues/1440)) ([d5ba357](https://github.com/cosmicspork/tracon/commit/d5ba3575ce69126efec09fa8b6cd061464a6671d))
* **setup:** a session drafts, tries and proposes repository build steps ([#1438](https://github.com/cosmicspork/tracon/issues/1438)) ([c0d512f](https://github.com/cosmicspork/tracon/commit/c0d512fea71729f4f604b1d29481dbcde41c4729))
* **spa:** an issue draft is one row in the queue and has its own page ([#1441](https://github.com/cosmicspork/tracon/issues/1441)) ([74ceb5f](https://github.com/cosmicspork/tracon/commit/74ceb5f76e88e3ec2527e93fc73342855e10b651))
* **spa:** sign policy from a diff, then push it to the mesh ([#1439](https://github.com/cosmicspork/tracon/issues/1439)) ([71c1af2](https://github.com/cosmicspork/tracon/commit/71c1af2c5108f3e8c04610044208a48bffb0b1c4))


### Bug Fixes

* **digitalocean:** a peer template refusal names the input that differs, and the asker shows it ([#1436](https://github.com/cosmicspork/tracon/issues/1436)) ([5bfd097](https://github.com/cosmicspork/tracon/commit/5bfd097f2ebf6fbc3be933526b9c4d39d6010051))
* **mesh:** the outbox drops a command whose deadline passed instead of delivering it ([#1432](https://github.com/cosmicspork/tracon/issues/1432)) ([0510702](https://github.com/cosmicspork/tracon/commit/05107029ab2c6d015a0ab0d50924ac44b8ba25d1))
* **nodes:** a node's runtime readiness is read again every 30s, not only at startup ([#1435](https://github.com/cosmicspork/tracon/issues/1435)) ([bcfaf8b](https://github.com/cosmicspork/tracon/commit/bcfaf8b826b036b0b819f645a4b6b6407f72e100))
* **policy:** pages and pastes that quote a denied path are asked, not refused ([#1442](https://github.com/cosmicspork/tracon/issues/1442)) ([ffb0316](https://github.com/cosmicspork/tracon/commit/ffb0316062b7fd06253cbdee7c33cd34ffe23f04))
* **session:** a session's preparation in its snapshot takes its tree back on the preparation's time ([#1433](https://github.com/cosmicspork/tracon/issues/1433)) ([63f8e6c](https://github.com/cosmicspork/tracon/commit/63f8e6c45295feee652a26f65a5cad59e0f8fa5f))
* **settings:** repository environments list and edit channel-record setups ([#1437](https://github.com/cosmicspork/tracon/issues/1437)) ([20fe3f1](https://github.com/cosmicspork/tracon/commit/20fe3f103b2a53492b323ba8f7598db3ccab7da8))
* **settings:** run notes take a name the operator routes accept, and the card shows refusals ([#1431](https://github.com/cosmicspork/tracon/issues/1431)) ([22616d9](https://github.com/cosmicspork/tracon/commit/22616d93def68e358a4b65118d5f875cbf568efd))
* **spa:** a review with no checks configured shows no failed-checks chip ([#1427](https://github.com/cosmicspork/tracon/issues/1427)) ([14a16fa](https://github.com/cosmicspork/tracon/commit/14a16fa862955b719c3cd297bd3a2b17cc8b50b2))
* **spa:** rollout history folds older settled rollouts behind Show N older ([#1429](https://github.com/cosmicspork/tracon/issues/1429)) ([6408df5](https://github.com/cosmicspork/tracon/commit/6408df50ae61b68b02d6ff72a0f06480279bb598))
* **spa:** scope the overscroll rule to macOS so WebKitGTK scrolls with the wheel ([#1430](https://github.com/cosmicspork/tracon/issues/1430)) ([2fd8132](https://github.com/cosmicspork/tracon/commit/2fd8132d9adcff61363236f2e96b1bf1e60544dc))
* **spa:** the declared-models editor stays open while it has unsaved edits ([#1428](https://github.com/cosmicspork/tracon/issues/1428)) ([f50744d](https://github.com/cosmicspork/tracon/commit/f50744dc926bbbf0e3e8d773fa0c2791d7956b59))

## [0.70.0](https://github.com/cosmicspork/tracon/compare/v0.69.0...v0.70.0) (2026-12-05)


### Features

* **cli:** tracon repo set takes --also-read, --needs-memory and --needs-cpu ([#1402](https://github.com/cosmicspork/tracon/issues/1402)) ([180def4](https://github.com/cosmicspork/tracon/commit/180def40923e0c699db51c0ae280b62b48cf9f92))
* **plugins:** a read-copy node relays its plugin page's API to the owner ([#1407](https://github.com/cosmicspork/tracon/issues/1407)) ([47e7782](https://github.com/cosmicspork/tracon/commit/47e77822821297d3e2c35f56b5802bf2ac3ff47a))


### Bug Fixes

* **catalogue:** send anthropic-version when listing an anthropic-shaped provider's models ([#1395](https://github.com/cosmicspork/tracon/issues/1395)) ([74d23f7](https://github.com/cosmicspork/tracon/commit/74d23f79ea7b2384ada933c52c8c1dcec5f48360))
* **cli:** an administrator route's 401 says to set TRACON_TOKEN ([#1405](https://github.com/cosmicspork/tracon/issues/1405)) ([c646d40](https://github.com/cosmicspork/tracon/commit/c646d40a1d38f0e17734c8b5d39def05a783fe7b))
* **cli:** refuse mesh move-home --node up front and say how to run it in a pod ([#1401](https://github.com/cosmicspork/tracon/issues/1401)) ([141451c](https://github.com/cosmicspork/tracon/commit/141451c91037fe9b22c89ba13da107181277e95e))
* **digitalocean:** a home node relays over its home_url with no hub_url ([#1400](https://github.com/cosmicspork/tracon/issues/1400)) ([d28eeb4](https://github.com/cosmicspork/tracon/commit/d28eeb43e347da4c2d83b291194d23d39f2ac91c))
* **plugins:** name the page's origin in the plugin-ui CSP so WebKit loads its data ([#1399](https://github.com/cosmicspork/tracon/issues/1399)) ([adf7be8](https://github.com/cosmicspork/tracon/commit/adf7be8b98f30faa7b886f7d3cc9531425e11e56))
* **plugins:** start plugins on a Kubernetes node whose state volume uses fsGroup ([#1404](https://github.com/cosmicspork/tracon/issues/1404)) ([8fc1fbc](https://github.com/cosmicspork/tracon/commit/8fc1fbcb22a065eb61bf45f81a7b52b6bf562d2a))
* **plugins:** the new owner of moved plugin data takes it without a manual restart ([#1406](https://github.com/cosmicspork/tracon/issues/1406)) ([30bfbc9](https://github.com/cosmicspork/tracon/commit/30bfbc954f9fb6fae1611f0922fdf9b6bd75790e))
* **repos:** a node that cannot build images says so instead of failing rebuilds ([#1398](https://github.com/cosmicspork/tracon/issues/1398)) ([ca8263d](https://github.com/cosmicspork/tracon/commit/ca8263dfa0acb21b41b931c4afc16c4d8be4b0f1))
* **repos:** hold a steps rebuild until the stock base is pinned ([#1397](https://github.com/cosmicspork/tracon/issues/1397)) ([bcfb68b](https://github.com/cosmicspork/tracon/commit/bcfb68b9f678288ca653901a45f5bcce9e8b2dd7))
* **repos:** waiting repository proposals from a migration can be declined ([#1403](https://github.com/cosmicspork/tracon/issues/1403)) ([6b36ade](https://github.com/cosmicspork/tracon/commit/6b36adee58eec51eb3213c95c7951319059c1a8a))
* **review:** stop drafting an open change when a review is resubmitted ([#1396](https://github.com/cosmicspork/tracon/issues/1396)) ([1709c6d](https://github.com/cosmicspork/tracon/commit/1709c6ddb832e2baae60b1677b4bacd41873328a))

## [0.69.0](https://github.com/cosmicspork/tracon/compare/v0.68.1...v0.69.0) (2026-12-04)


### ⚠ BREAKING CHANGES

* **repo:** retire recipe offers; a channel's record replicates instead ([#1349](https://github.com/cosmicspork/tracon/issues/1349))

### Features

* **agent:** sub-agents that persist, take messages and wind down on a budget ([#1333](https://github.com/cosmicspork/tracon/issues/1333)) ([9712541](https://github.com/cosmicspork/tracon/commit/97125413def173c7c5c60e0ce4209c44f0d0354b))
* **approval:** show an issue_edit's card as a diff against the issue ([#1319](https://github.com/cosmicspork/tracon/issues/1319)) ([d572154](https://github.com/cosmicspork/tracon/commit/d572154874d06532f583bb23e3716586f5bee5a8))
* **auth:** sign in once at home, and home vouches for you on every node ([#1363](https://github.com/cosmicspork/tracon/issues/1363)) ([7afc4bc](https://github.com/cosmicspork/tracon/commit/7afc4bc5ad409f29497309b1658a49eb0953bd8b))
* **channels:** a channel's launch manifest and grants are its signed records ([#1353](https://github.com/cosmicspork/tracon/issues/1353)) ([daa5c9f](https://github.com/cosmicspork/tracon/commit/daa5c9fc1a4ab15b5d164b981d047d208fde192f))
* **channels:** a channel's shared bindings are its operator-signed record ([#1352](https://github.com/cosmicspork/tracon/issues/1352)) ([c5b390e](https://github.com/cosmicspork/tracon/commit/c5b390ef49eb95abe0bc88fee47e5a5edf08b454))
* **channels:** manifest items and grants nodes held differently wait for the operator ([#1358](https://github.com/cosmicspork/tracon/issues/1358)) ([6318805](https://github.com/cosmicspork/tracon/commit/63188058b62459e6b00edfe90d9d33faef5b5b50))
* **cli:** tracon session start, a session from a plain prompt ([#1308](https://github.com/cosmicspork/tracon/issues/1308)) ([dfc2d62](https://github.com/cosmicspork/tracon/commit/dfc2d62435081dec28519179714232647eea04f4))
* **config:** group DigitalOcean's template settings under [digitalocean.templates] ([#1317](https://github.com/cosmicspork/tracon/issues/1317)) ([ab8d74e](https://github.com/cosmicspork/tracon/commit/ab8d74e987ba3919ceb89d565a966291a88f8c96))
* **config:** name the session limit keys the same on every runtime ([#1316](https://github.com/cosmicspork/tracon/issues/1316)) ([8400fde](https://github.com/cosmicspork/tracon/commit/8400fdefe2014d46137cbb20d0bcad1cb8ae0e2e))
* **credentials:** a credential is a record on its channels, written by its origin ([#1356](https://github.com/cosmicspork/tracon/issues/1356)) ([0250edf](https://github.com/cosmicspork/tracon/commit/0250edf25a8bb90c92d088f6da1feb97824b42ff))
* **follow:** hand a failed check on the published revision back to its session ([#1331](https://github.com/cosmicspork/tracon/issues/1331)) ([3fcf9db](https://github.com/cosmicspork/tracon/commit/3fcf9dbb6abd96502ee62776d4635c91cf28e64a))
* **follow:** record the head SHA and conflict state, follow each change once, back off when rate-limited ([#1313](https://github.com/cosmicspork/tracon/issues/1313)) ([c333055](https://github.com/cosmicspork/tracon/commit/c333055e5ecd54fdc49194c1e6d8315e9226f467))
* **mcp:** forge issue tools: read, list, create, edit, close, reopen and comment ([#1314](https://github.com/cosmicspork/tracon/issues/1314)) ([859361a](https://github.com/cosmicspork/tracon/commit/859361ad60c120a6cad9a0cf4094aaade6422dd1))
* **mcp:** plugin_write_status reports a write sent to a plugin's owner ([#1379](https://github.com/cosmicspork/tracon/issues/1379)) ([351e452](https://github.com/cosmicspork/tracon/commit/351e452e9804924ccc06a0d4113237b95f798b74))
* **mcp:** revise report_issue drafts and publish them through issue_create ([#1321](https://github.com/cosmicspork/tracon/issues/1321)) ([f63261a](https://github.com/cosmicspork/tracon/commit/f63261ae37815243f2209a19e26ed437a21be97c))
* **mcp:** session tools, so an agent can start, read, message and stop sessions ([#1334](https://github.com/cosmicspork/tracon/issues/1334)) ([b49c57c](https://github.com/cosmicspork/tracon/commit/b49c57c4f094d7d69d60f81d3d2b5e016001660d))
* **mcp:** web_search through the node's one configured provider ([#1323](https://github.com/cosmicspork/tracon/issues/1323)) ([0d03f41](https://github.com/cosmicspork/tracon/commit/0d03f41632787b8e500d006dcf3c6a421d947c41))
* **mesh:** a mesh member answers the cards of channels it does not hold ([#1361](https://github.com/cosmicspork/tracon/issues/1361)) ([7c0d387](https://github.com/cosmicspork/tracon/commit/7c0d387cd09d4ddc624a0d2f73a2f604159b11df))
* **mesh:** a node can be the mesh's home, serving the hub itself ([#1345](https://github.com/cosmicspork/tracon/issues/1345)) ([ba98e52](https://github.com/cosmicspork/tracon/commit/ba98e52bbac7a664f1bc64663bd6a08cc27c3224))
* **mesh:** a node shows the cards of channels it does not hold ([#1360](https://github.com/cosmicspork/tracon/issues/1360)) ([4c2a8de](https://github.com/cosmicspork/tracon/commit/4c2a8de535e54761c7dea6d5dea68957f8e0f9bf))
* **mesh:** move a mesh from its standalone hub to a home node ([#1346](https://github.com/cosmicspork/tracon/issues/1346)) ([bc2f393](https://github.com/cosmicspork/tracon/commit/bc2f39383a35da08b750d873bd5cab8f03ea02c7))
* **mesh:** no list of the routes a peer may reach, nor of keys it may not change ([#1368](https://github.com/cosmicspork/tracon/issues/1368)) ([3b1bc0b](https://github.com/cosmicspork/tracon/commit/3b1bc0b2ed3d21c998fca67dafc28e53562f9941))
* **mesh:** queued answers, shown channels' pushes, and holds/shows in Settings ([#1362](https://github.com/cosmicspork/tracon/issues/1362)) ([a51c1e2](https://github.com/cosmicspork/tracon/commit/a51c1e2260b07527855b68ac449b9c240f612b6a))
* **mesh:** the operator key, not admin_peers, decides what a peer may change ([#1367](https://github.com/cosmicspork/tracon/issues/1367)) ([f38ebbd](https://github.com/cosmicspork/tracon/commit/f38ebbded68233a3da2df696b6af53b4ca3512a4))
* **mesh:** who is in the mesh is its operator-signed node list ([#1359](https://github.com/cosmicspork/tracon/issues/1359)) ([dae03f2](https://github.com/cosmicspork/tracon/commit/dae03f2d473deeab8f41728db99b466c6a5e5046))
* **placement:** show each runtime's limits before a start and refuse one short of the repository's needs ([#1341](https://github.com/cosmicspork/tracon/issues/1341)) ([7c61b32](https://github.com/cosmicspork/tracon/commit/7c61b3217be4046fe2f3170e858172f63d1c2934))
* **plugin:** list a plugin's tools from its manifest without starting it ([#1315](https://github.com/cosmicspork/tracon/issues/1315)) ([b5e1eb3](https://github.com/cosmicspork/tracon/commit/b5e1eb31cb27f1157473caec2df542c603c8c2d3))
* **plugins:** move a replicated plugin's data to another owner ([#1378](https://github.com/cosmicspork/tracon/issues/1378)) ([8f0a6ec](https://github.com/cosmicspork/tracon/commit/8f0a6ec01cbc0bd0b512e64c2fcd2c405eeda692))
* **plugins:** one owner node per plugin and channel (part 1) ([#1374](https://github.com/cosmicspork/tracon/issues/1374)) ([af9251b](https://github.com/cosmicspork/tracon/commit/af9251b5babda8f3611b726f0c4ee84e71fee0fd))
* **plugins:** reads off the owner answered from the read copy ([#1376](https://github.com/cosmicspork/tracon/issues/1376)) ([4b6505b](https://github.com/cosmicspork/tracon/commit/4b6505b44b10ff12c58e66578eb33ca07a86f01a))
* **plugins:** serve plugin pages on the node's own origin ([#1342](https://github.com/cosmicspork/tracon/issues/1342)) ([97b5ab5](https://github.com/cosmicspork/tracon/commit/97b5ab54060b7d651479f6ae41a6cb620716c62a))
* **plugins:** the owner's snapshots become read copies on the channel's other nodes ([#1375](https://github.com/cosmicspork/tracon/issues/1375)) ([231ddbf](https://github.com/cosmicspork/tracon/commit/231ddbfe13e40f239a0dabfe4fe8952ece0d3532))
* **plugins:** which plugins the mesh runs is its operator-signed record ([#1357](https://github.com/cosmicspork/tracon/issues/1357)) ([cda2a47](https://github.com/cosmicspork/tracon/commit/cda2a47ea618079cc84654b0256eb7409b45c624))
* **plugins:** writes off the owner sent to it, queued while it is away ([#1377](https://github.com/cosmicspork/tracon/issues/1377)) ([2791f27](https://github.com/cosmicspork/tracon/commit/2791f2794c50c50ab101a26dfbdad2d6d97c9473))
* **policy:** rotate the operator key and pin it on a node with none ([#1344](https://github.com/cosmicspork/tracon/issues/1344)) ([d78709a](https://github.com/cosmicspork/tracon/commit/d78709aa2bbc316634409a280305aead7e6140bc))
* **policy:** the policy key is the operator key, held on more than one node ([#1343](https://github.com/cosmicspork/tracon/issues/1343)) ([2e56475](https://github.com/cosmicspork/tracon/commit/2e56475cb9db5f38f6de13763489b353db753059))
* **providers:** list each provider's models from the provider, with node.toml as overrides ([#1326](https://github.com/cosmicspork/tracon/issues/1326)) ([90dfc15](https://github.com/cosmicspork/tracon/commit/90dfc15f9ebdb44db6c3a665f56865069b6a2891))
* **repo:** [[repo]] tables move into the channels' records ([#1348](https://github.com/cosmicspork/tracon/issues/1348)) ([0be0a8c](https://github.com/cosmicspork/tracon/commit/0be0a8c034a21ead3fb2c3a8faebe9317c1de999))
* **repo:** a change without the operator key goes to the key for the operator to confirm ([#1351](https://github.com/cosmicspork/tracon/issues/1351)) ([f6d8105](https://github.com/cosmicspork/tracon/commit/f6d8105cb318a08d3b1a041dd35ddcf4ff6c63d0))
* **repo:** a changed record rebuilds where it was built, with build state per node ([#1350](https://github.com/cosmicspork/tracon/issues/1350)) ([412a9fa](https://github.com/cosmicspork/tracon/commit/412a9fa33ecbb157593d2b01ac74edfdda9ddb07))
* **repo:** a channel owns a repository's setup, signed by the operator key ([#1347](https://github.com/cosmicspork/tracon/issues/1347)) ([bb9a4d9](https://github.com/cosmicspork/tracon/commit/bb9a4d9c2c20a08b66e0a6aa3a065b0f7b152358))
* **repo:** retire recipe offers; a channel's record replicates instead ([#1349](https://github.com/cosmicspork/tracon/issues/1349)) ([863b51a](https://github.com/cosmicspork/tracon/commit/863b51a0767b21834d939bc124014935c09783e4))
* **reviews:** a Reviews page for every review and what its change did after publication ([#1340](https://github.com/cosmicspork/tracon/issues/1340)) ([d4583af](https://github.com/cosmicspork/tracon/commit/d4583af7906115738e75d8d3bb6d262604385db4))
* **reviews:** reviews from one coordinator's sessions go together ([#1381](https://github.com/cosmicspork/tracon/issues/1381)) ([7439a2c](https://github.com/cosmicspork/tracon/commit/7439a2c4d6bef4c0d6619b450901bcd0638ad967))
* **schedule:** keep a schedule on another node, and list each node's to its peers ([#1328](https://github.com/cosmicspork/tracon/issues/1328)) ([c19c1ad](https://github.com/cosmicspork/tracon/commit/c19c1ade0c80a488d979af5943f20d66d631e619))
* **schedule:** one-off and repeating session starts, kept on the node that runs them ([#1327](https://github.com/cosmicspork/tracon/issues/1327)) ([df7232d](https://github.com/cosmicspork/tracon/commit/df7232d72cce05bd9611a705dfc115b771b0bc32))
* **session:** a session nobody started by hand gives its sandbox back while it waits ([#1330](https://github.com/cosmicspork/tracon/issues/1330)) ([dca0e3d](https://github.com/cosmicspork/tracon/commit/dca0e3d54ab386a1421920ec56aa687c76c72cf5))
* **session:** an out-of-memory end names the limit hit and the key that sets it ([#1325](https://github.com/cosmicspork/tracon/issues/1325)) ([51e80dd](https://github.com/cosmicspork/tracon/commit/51e80ddabad0f4e7fb43b6f73fb00b3fde085383))
* **session:** coordinator session kind, node side ([#1335](https://github.com/cosmicspork/tracon/issues/1335)) ([b7e6684](https://github.com/cosmicspork/tracon/commit/b7e668493b9696e95ad63e6df012f1b98113416d))
* **session:** read other repositories beside the session's own ([#1337](https://github.com/cosmicspork/tracon/issues/1337)) ([ef6c64a](https://github.com/cosmicspork/tracon/commit/ef6c64a95ca388d7fbaed9f3d0548a8beca966d8))
* **session:** record where a session executes, and let a start choose it ([#1322](https://github.com/cosmicspork/tracon/issues/1322)) ([f7207f4](https://github.com/cosmicspork/tracon/commit/f7207f4e0ce1e4e7cb663edefee32fe743fa237d))
* **settings:** four tabs by where a setting applies, with a channel and a node switcher ([#1373](https://github.com/cosmicspork/tracon/issues/1373)) ([6e10251](https://github.com/cosmicspork/tracon/commit/6e102517c599497fdab4495203e7ac1c0e7843a8))
* **settings:** one node switcher for node-scope settings, and --node in the CLI ([#1370](https://github.com/cosmicspork/tracon/issues/1370)) ([63d404c](https://github.com/cosmicspork/tracon/commit/63d404c619cefc66224c65130f08ce2d4c36215c))
* **setup:** allow a setup proposal and restart the session in the new setup ([#1338](https://github.com/cosmicspork/tracon/issues/1338)) ([9801dab](https://github.com/cosmicspork/tracon/commit/9801dab55b4f515b285a70dc9e589c316c4b2f9f))
* **setup:** offer the repository setup tools to harnesses the operator runs ([#1339](https://github.com/cosmicspork/tracon/issues/1339)) ([3c071a8](https://github.com/cosmicspork/tracon/commit/3c071a850e4a28521a739904795e84216e9ea95a))
* **spa:** coordinator in the composer, its sessions' lane, and Home grouping ([#1336](https://github.com/cosmicspork/tracon/issues/1336)) ([64fc6a0](https://github.com/cosmicspork/tracon/commit/64fc6a04f43c5268802f601514cf7db8559ac009))
* **spa:** show and choose where a session executes ([#1324](https://github.com/cosmicspork/tracon/issues/1324)) ([f250096](https://github.com/cosmicspork/tracon/commit/f2500962ba77cb0f50c4794b73585a47b996d3ac))
* **spa:** the kind chip opens what a session may and may not do ([#1311](https://github.com/cosmicspork/tracon/issues/1311)) ([b0778a1](https://github.com/cosmicspork/tracon/commit/b0778a14b4477cfd3fa091960f5641110f999650))


### Bug Fixes

* **harness:** pin Claude Code 2.1.335 ([#1320](https://github.com/cosmicspork/tracon/issues/1320)) ([30a4d6c](https://github.com/cosmicspork/tracon/commit/30a4d6c96c99f87868d3a3100681e513ce1950d5))
* **mesh:** build a DigitalOcean template only for a node that shares a channel ([#1366](https://github.com/cosmicspork/tracon/issues/1366)) ([64fedc1](https://github.com/cosmicspork/tracon/commit/64fedc17cd13e97d3c11777e8cad8d2f990995f7))
* **mesh:** refuse a forwarded verdict for a review this node does not own ([#1309](https://github.com/cosmicspork/tracon/issues/1309)) ([8bd5dd6](https://github.com/cosmicspork/tracon/commit/8bd5dd6fd818d128cf4b3aab3d45ffe3a3e02690))
* **plugin:** a plugin with no tools is never started to list them ([#1371](https://github.com/cosmicspork/tracon/issues/1371)) ([d220caa](https://github.com/cosmicspork/tracon/commit/d220caa427ab5f0ec4b68aad0a2c06c1fe1a1cfd))
* **providers:** a sign-in callback listens on IPv4 alone where the host has no IPv6 ([#1354](https://github.com/cosmicspork/tracon/issues/1354)) ([f8ee5f7](https://github.com/cosmicspork/tracon/commit/f8ee5f77af885c047716db7be71f321ae14490cd))

## [0.68.1](https://github.com/cosmicspork/tracon/compare/v0.68.0...v0.68.1) (2026-12-02)


### Bug Fixes

* the node image's @tracon/ui files, and an import answered before its stream ended ([#1276](https://github.com/cosmicspork/tracon/issues/1276)) ([fef444e](https://github.com/cosmicspork/tracon/commit/fef444e13507979208216c46c421c7749b50a731))

## [0.68.0](https://github.com/cosmicspork/tracon/compare/v0.67.0...v0.68.0) (2026-12-02)


### Features

* **review:** open a pull request from a fork with submit_review's head_project ([#1269](https://github.com/cosmicspork/tracon/issues/1269)) ([f6f19be](https://github.com/cosmicspork/tracon/commit/f6f19be546d46280d15292d6de75b7d7bb54f339))
* **spa:** bloom navigation on phones ([#1271](https://github.com/cosmicspork/tracon/issues/1271)) ([9e88936](https://github.com/cosmicspork/tracon/commit/9e8893614c1d5c7169e82b7ad69f9a491cd918bc))
* **ui:** a tone on rows, shared by the interface and plugins ([#1270](https://github.com/cosmicspork/tracon/issues/1270)) ([4188670](https://github.com/cosmicspork/tracon/commit/41886705f3b0799294827310433446c6ec0d18c1))
* **ui:** share the chip, meter, header, banner, popover and icon names ([#1273](https://github.com/cosmicspork/tracon/issues/1273)) ([eb9fd03](https://github.com/cosmicspork/tracon/commit/eb9fd0370b7113aa715b360bc3e055ca2fb3306d))


### Bug Fixes

* **spa:** stop the queue's global .meter collapsing the usage card ([#1268](https://github.com/cosmicspork/tracon/issues/1268)) ([385daa1](https://github.com/cosmicspork/tracon/commit/385daa1ec60aca38825a0037c8cee3814f41acb7))

## [0.67.0](https://github.com/cosmicspork/tracon/compare/v0.66.0...v0.67.0) (2026-12-01)


### Features

* **digitalocean:** remove a template's source from the registry once it is ready ([#1255](https://github.com/cosmicspork/tracon/issues/1255)) ([ba3c4e3](https://github.com/cosmicspork/tracon/commit/ba3c4e35533f15356ea334e07b5d6104228efa90))
* **plugins:** events/subscribe for work items a plugin created ([#1251](https://github.com/cosmicspork/tracon/issues/1251)) ([fd8861f](https://github.com/cosmicspork/tracon/commit/fd8861fdf0f2645970053bd7eadf54f015dadbcf))
* **plugins:** hold a plugin's asked node call for the operator ([#1252](https://github.com/cosmicspork/tracon/issues/1252)) ([a6f6d0e](https://github.com/cosmicspork/tracon/commit/a6f6d0e55e84e398876c3e02f77a200b5a400417))
* **plugins:** work/create, work/show and work/list node methods ([#1250](https://github.com/cosmicspork/tracon/issues/1250)) ([0f15092](https://github.com/cosmicspork/tracon/commit/0f150929e47c732c6ec02a7ddac311a336579653))
* **spa:** redesign the home page and its composer ([#1248](https://github.com/cosmicspork/tracon/issues/1248)) ([68f52ac](https://github.com/cosmicspork/tracon/commit/68f52aca761bccfb62c3625ee9677f5a465ba1ec))


### Bug Fixes

* **checks:** run a preparation's steps in one sandbox ([#1235](https://github.com/cosmicspork/tracon/issues/1235)) ([2afc5ed](https://github.com/cosmicspork/tracon/commit/2afc5ed5e057f58345b48e01a76c47b4a658962e))
* **checks:** run no node-wide checks; say why a review has none ([#1249](https://github.com/cosmicspork/tracon/issues/1249)) ([1f05cbf](https://github.com/cosmicspork/tracon/commit/1f05cbfb520995e375eef20271066dc74aafa42b))
* **checks:** wait in line rather than run where the channel rules the runtime out ([#1258](https://github.com/cosmicspork/tracon/issues/1258)) ([7dd4596](https://github.com/cosmicspork/tracon/commit/7dd459636221cf928a72ad456b6af4ebffadaf0c))
* **digitalocean:** keep a builder's ready templates while it is away ([#1257](https://github.com/cosmicspork/tracon/issues/1257)) ([e25d9bf](https://github.com/cosmicspork/tracon/commit/e25d9bf3f85fcd02b3788f6940b321cf9af9dad4))
* **mesh:** close a peer's card here once its owner says it is no longer waiting ([#1247](https://github.com/cosmicspork/tracon/issues/1247)) ([19219f8](https://github.com/cosmicspork/tracon/commit/19219f82cd2107991aebc2cd5696f50482685087))
* **mesh:** never reopen a closed peer card from a replayed listing ([#1241](https://github.com/cosmicspork/tracon/issues/1241)) ([1662bd8](https://github.com/cosmicspork/tracon/commit/1662bd827f5b4927a71c0b41029530b11fdb4a48))
* **notify:** announce only what is still waiting once the queue settles ([#1245](https://github.com/cosmicspork/tracon/issues/1245)) ([95b65a6](https://github.com/cosmicspork/tracon/commit/95b65a60905889819205c27c78181feaf7c31253))
* **spa:** stop the page rubber-banding on desktop ([#1233](https://github.com/cosmicspork/tracon/issues/1233)) ([7d3cd52](https://github.com/cosmicspork/tracon/commit/7d3cd529bf9dff4d09d5889e77085a6471612a1a))
* **ui:** register the bun test svelte loader synchronously ([#1228](https://github.com/cosmicspork/tracon/issues/1228)) ([09da8ff](https://github.com/cosmicspork/tracon/commit/09da8ffec782b039982a22d296d670af00aa6c2c))

## [0.66.0](https://github.com/cosmicspork/tracon/compare/v0.65.0...v0.66.0) (2026-11-30)


### Features

* **spa:** redesign the session transcript ([#1227](https://github.com/cosmicspork/tracon/issues/1227)) ([d13a4e3](https://github.com/cosmicspork/tracon/commit/d13a4e3660dfba0220ede1ba0126fc9ab164d8a4))


### Bug Fixes

* **spa:** plugin pages may write the clipboard ([#1224](https://github.com/cosmicspork/tracon/issues/1224)) ([084d228](https://github.com/cosmicspork/tracon/commit/084d228ee23bb222f22aad03836bacc72da67fc0))

## [0.65.0](https://github.com/cosmicspork/tracon/compare/v0.64.0...v0.65.0) (2026-11-29)


### Features

* **node:** raise the plugin page request limit to 16 MiB ([#1220](https://github.com/cosmicspork/tracon/issues/1220)) ([4e30d28](https://github.com/cosmicspork/tracon/commit/4e30d28029bce02d61724227171d195f3479937e))
* **ui:** self-hosted Atkinson Hyperlegible Next and Monaspice fonts ([#1219](https://github.com/cosmicspork/tracon/issues/1219)) ([d57a1d6](https://github.com/cosmicspork/tracon/commit/d57a1d69a1a04d7dd785efcf6dcd109386279b8e))


### Bug Fixes

* **node:** retry a failed boundary setup; tracon setup runs it in the running node ([#1218](https://github.com/cosmicspork/tracon/issues/1218)) ([04b1720](https://github.com/cosmicspork/tracon/commit/04b17200935a9c8b3f2a87591478596ef91db9eb))
* **node:** the sweep leaves a bundle download under way a day to finish ([#1217](https://github.com/cosmicspork/tracon/issues/1217)) ([59b520c](https://github.com/cosmicspork/tracon/commit/59b520cfd7464b6cd6a21dfa85dd2686b53348b8))

## [0.64.0](https://github.com/cosmicspork/tracon/compare/v0.63.0...v0.64.0) (2026-11-27)


### Features

* **spa:** Branch and Commits inside On the forge, one plain line on what ships ([#1212](https://github.com/cosmicspork/tracon/issues/1212)) ([519a481](https://github.com/cosmicspork/tracon/commit/519a48133b2929028de47cba34ee25fddc6ad844))
* **spa:** review page explanations behind Help popovers ([#1214](https://github.com/cosmicspork/tracon/issues/1214)) ([efe4af1](https://github.com/cosmicspork/tracon/commit/efe4af120548241369733991c81195550dbd6aab))

## [0.63.0](https://github.com/cosmicspork/tracon/compare/v0.62.0...v0.63.0) (2026-11-26)


### Features

* **node,spa:** review dependencies, approval waits on the review it publishes after ([#1207](https://github.com/cosmicspork/tracon/issues/1207)) ([96908f8](https://github.com/cosmicspork/tracon/commit/96908f891ac2c2ea257e805fbe8f76c0ae56995b))
* **node:** check_run returns a run id, polled with check_run_status ([#1208](https://github.com/cosmicspork/tracon/issues/1208)) ([e377d0b](https://github.com/cosmicspork/tracon/commit/e377d0bbcb1b8d88f81fc6161a4e8f04f244c287))
* **node:** let a plugin withdraw a card it raised (approval/withdraw) ([#1206](https://github.com/cosmicspork/tracon/issues/1206)) ([5f4a6bd](https://github.com/cosmicspork/tracon/commit/5f4a6bd1396c633b664dc5a310897f5eefa87040))
* **node:** review_status shows external callers the node's checks on their submission ([#1209](https://github.com/cosmicspork/tracon/issues/1209)) ([e1b59a8](https://github.com/cosmicspork/tracon/commit/e1b59a832abb3692610be30a3200fbc53d6baefc))
* **spa:** collapse review Threads to one line under the diff ([#1204](https://github.com/cosmicspork/tracon/issues/1204)) ([4075e2f](https://github.com/cosmicspork/tracon/commit/4075e2f484028315572d6fc13b07d7e375f9721a))
* **spa:** edit the forge text in On the forge's Source tab, see and clear your edits ([#1202](https://github.com/cosmicspork/tracon/issues/1202)) ([645fcc6](https://github.com/cosmicspork/tracon/commit/645fcc6f80394150921415372b5a21a2fc653fb8))
* **spa:** fold stale shown work to one line under the current note ([#1203](https://github.com/cosmicspork/tracon/issues/1203)) ([a191b1f](https://github.com/cosmicspork/tracon/commit/a191b1fa116d0a05642199c647875b56aa8562a0))
* **spa:** name the review and say its checks, reviewer and task in one header line ([#1201](https://github.com/cosmicspork/tracon/issues/1201)) ([e3be59a](https://github.com/cosmicspork/tracon/commit/e3be59a85b0c405286a09c069e2617625df31171))
* **spa:** one file list on a review: the diff, folded, and the same frame to edit it ([#1205](https://github.com/cosmicspork/tracon/issues/1205)) ([4a6bec8](https://github.com/cosmicspork/tracon/commit/4a6bec830e38dced04bd4a93fb267f8418d24fdf))


### Bug Fixes

* **node:** snapshots clone a missing managed clone and repair its origin/HEAD ([#1210](https://github.com/cosmicspork/tracon/issues/1210)) ([486abbf](https://github.com/cosmicspork/tracon/commit/486abbf0fefaa14429f40eb756749023db106dba))

## [0.62.0](https://github.com/cosmicspork/tracon/compare/v0.61.0...v0.62.0) (2026-11-25)


### Features

* **recipes:** carry build steps in a recipe offer, applied by default ([#1187](https://github.com/cosmicspork/tracon/issues/1187)) ([87de152](https://github.com/cosmicspork/tracon/commit/87de152084620f01b748388648c9daf8ef888bf9))


### Bug Fixes

* **apple:** name a base already held by digest as configured ([#1186](https://github.com/cosmicspork/tracon/issues/1186)) ([58e7506](https://github.com/cosmicspork/tracon/commit/58e750629478cbc99c1521c9b9de4e7d499a3547))
* **apple:** say what the converge is doing while the base is not pinned ([#1185](https://github.com/cosmicspork/tracon/issues/1185)) ([f3b2c84](https://github.com/cosmicspork/tracon/commit/f3b2c847e01b04b1ea9ebc343f5a78d78338da37))
* **cli:** print whole node ids in tracon mesh members ([#1184](https://github.com/cosmicspork/tracon/issues/1184)) ([e9ff524](https://github.com/cosmicspork/tracon/commit/e9ff5247290970d9f93b9dd882fdb9493ebbf2d8))
* **gc:** retire a managed clone's builds once its entry is removed ([#1180](https://github.com/cosmicspork/tracon/issues/1180)) ([2c535f7](https://github.com/cosmicspork/tracon/commit/2c535f7982c27134a7db0568001a2a10cbf14d31))
* **node:** list only external harnesses under Your own agents ([#1181](https://github.com/cosmicspork/tracon/issues/1181)) ([849b369](https://github.com/cosmicspork/tracon/commit/849b369940e98501e333e138badec11e041b4a44))
* **plugin:** say a release with no assets is still being published ([#1179](https://github.com/cosmicspork/tracon/issues/1179)) ([3e20258](https://github.com/cosmicspork/tracon/commit/3e20258b98454e11c11d5fe4f77f78359d8dbf43))
* **spa:** hide a plugin's frame until it loads ([#1175](https://github.com/cosmicspork/tracon/issues/1175)) ([b98b0a4](https://github.com/cosmicspork/tracon/commit/b98b0a4297939b51c4c30cffc1e5292ca46919ca))
* **spa:** keep a repository removal visible until it is saved ([#1182](https://github.com/cosmicspork/tracon/issues/1182)) ([50bcd31](https://github.com/cosmicspork/tracon/commit/50bcd31b6d86b7888077a97b48929e338ce0d1c3))
* **spa:** never offer a default channel the node does not have for update cards ([#1183](https://github.com/cosmicspork/tracon/issues/1183)) ([3461d97](https://github.com/cosmicspork/tracon/commit/3461d97098d78e83efc43c9022b182debdd1a698))

## [0.61.0](https://github.com/cosmicspork/tracon/compare/v0.60.0...v0.61.0) (2026-11-24)


### Features

* **node:** split [external] run_containers into check_run and check_submissions ([#1161](https://github.com/cosmicspork/tracon/issues/1161)) ([35135f5](https://github.com/cosmicspork/tracon/commit/35135f53668edba1516d12a04ba77a3c1e646e9e))
* **node:** trim, cap and take turns with the warm-up's build output ([#1166](https://github.com/cosmicspork/tracon/issues/1166)) ([b23cbf3](https://github.com/cosmicspork/tracon/commit/b23cbf373b3ce966d4b9383bd30a96681c062057))
* **spa,node:** a review history screen at /reviews ([#1162](https://github.com/cosmicspork/tracon/issues/1162)) ([0a2511d](https://github.com/cosmicspork/tracon/commit/0a2511d9ac9566a76326174a1e9fe296e3e00650))
* **spa,node:** full-page plugin pages, per-channel open buttons and customizable navigation ([#1154](https://github.com/cosmicspork/tracon/issues/1154)) ([3757b1d](https://github.com/cosmicspork/tracon/commit/3757b1db5fe6914e6e965a9a1883530f4b867cac))
* **ui:** @tracon/ui, shared tokens, base styles and a theme bridge plugins build in ([#1153](https://github.com/cosmicspork/tracon/issues/1153)) ([6f44a65](https://github.com/cosmicspork/tracon/commit/6f44a65750c03965b148c483d41a133440ce9636))
* **ui:** ship the interface's Svelte components in @tracon/ui ([#1167](https://github.com/cosmicspork/tracon/issues/1167)) ([b55d493](https://github.com/cosmicspork/tracon/commit/b55d493482c1a84f30bbe91933f8131bbbcd4627))


### Bug Fixes

* **node:** key a snapshot's Cargo.lock on its third-party packages ([#1164](https://github.com/cosmicspork/tracon/issues/1164)) ([b6faa0f](https://github.com/cosmicspork/tracon/commit/b6faa0f567a788a30b87390fcf68d555f2e8b0f3))
* **spa,node:** list only waiting recipe offers, and each decided one on its entry ([#1165](https://github.com/cosmicspork/tracon/issues/1165)) ([0d86410](https://github.com/cosmicspork/tracon/commit/0d8641094a09136fc129421730a65c965b1abe49))
* **spa:** say a decided review's threads are read-only ([#1160](https://github.com/cosmicspork/tracon/issues/1160)) ([3470dcc](https://github.com/cosmicspork/tracon/commit/3470dcc86dff23a569e0ac1214a4d2e1ee0e0efe))

## [0.60.0](https://github.com/cosmicspork/tracon/compare/v0.59.0...v0.60.0) (2026-11-23)


### ⚠ BREAKING CHANGES

* **mesh:** take presence from the hub and send hello only on change ([#1146](https://github.com/cosmicspork/tracon/issues/1146))
* **mesh:** mirror reviews as events and push detail to watching peers ([#1147](https://github.com/cosmicspork/tracon/issues/1147))

### Features

* **mesh:** mirror reviews as events and push detail to watching peers ([#1147](https://github.com/cosmicspork/tracon/issues/1147)) ([af24639](https://github.com/cosmicspork/tracon/commit/af24639d78766e6a3c683e83b18b60b25c417163))
* **mesh:** take presence from the hub and send hello only on change ([#1146](https://github.com/cosmicspork/tracon/issues/1146)) ([74bcb02](https://github.com/cosmicspork/tracon/commit/74bcb02174984980b58af445ed28f19bb0abcfa3))
* **node,proto:** take a channel member's repository image from DOCR by a signed digest ([#1127](https://github.com/cosmicspork/tracon/issues/1127)) ([7b8bdaf](https://github.com/cosmicspork/tracon/commit/7b8bdafef50c1af834bd495e1e0f82a3c4741551))
* **node,spa:** add a per-repository artefact stash for sessions (stash_put, stash_get) ([#1123](https://github.com/cosmicspork/tracon/issues/1123)) ([2166300](https://github.com/cosmicspork/tracon/commit/21663008474e8bf12c97d9f4af73901c596c7c24))
* **node,spa:** add Postgres and Redis catalogue services with a persistent volume per repository ([#1124](https://github.com/cosmicspork/tracon/issues/1124)) ([3611d5c](https://github.com/cosmicspork/tracon/commit/3611d5c07c9f556ebca72310c1adfc0c4bb84cc5))
* **node,spa:** addressable review threads bound to revision, path and side ([#1118](https://github.com/cosmicspork/tracon/issues/1118)) ([35c7cf8](https://github.com/cosmicspork/tracon/commit/35c7cf8265fb5e4419b0e6a55ce91c205fdce3f8))
* **node,spa:** brokered provider CLI with an argv-prefix allow list ([#1126](https://github.com/cosmicspork/tracon/issues/1126)) ([eba30c9](https://github.com/cosmicspork/tracon/commit/eba30c9ff774e0cc2d092d8305906758a264c080))
* **node,spa:** close a work item on merge, with optional explicit acceptance ([#1119](https://github.com/cosmicspork/tracon/issues/1119)) ([26fdaaa](https://github.com/cosmicspork/tracon/commit/26fdaaa778012420ae7d8ab201ae7d10f56b84aa))
* **node,spa:** data contract v1, an export-only round of every record kind ([#1125](https://github.com/cosmicspork/tracon/issues/1125)) ([e6d00b4](https://github.com/cosmicspork/tracon/commit/e6d00b4cb8e6c6aa13aa56fe06ee2786001e41de))
* **node,spa:** give the session workspace a read-only origin through the gateway ([#1122](https://github.com/cosmicspork/tracon/issues/1122)) ([2cf063f](https://github.com/cosmicspork/tracon/commit/2cf063fda3834521a60142b7ba731ea773a6375b))
* **node,spa:** let an admin peer allow a node's admin cards with a signed statement ([#1134](https://github.com/cosmicspork/tracon/issues/1134)) ([01ab4a7](https://github.com/cosmicspork/tracon/commit/01ab4a71425961fb9b4b3677ccdcfad2342e54f6))
* **node,spa:** let an admin peer run a node's plugin, grant, channel, recipe and restart actions ([#1136](https://github.com/cosmicspork/tracon/issues/1136)) ([718941a](https://github.com/cosmicspork/tracon/commit/718941a4be2fbd78e03005eaa225d73a602d23d8))
* **node,spa:** narrow where a plugin is offered with [[plugin]] channels ([#1133](https://github.com/cosmicspork/tracon/issues/1133)) ([90346cf](https://github.com/cosmicspork/tracon/commit/90346cfbc073b53649a08ddf376bfbd62db59b46))
* **node,spa:** preview the exact outgoing title and body as sanitized Markdown ([#1111](https://github.com/cosmicspork/tracon/issues/1111)) ([0a7d160](https://github.com/cosmicspork/tracon/commit/0a7d160dd94247aefa1d251eaf6b29ebc048e653))
* **node,spa:** review diff line numbers, highlighting, wrap and pinned context ([#1129](https://github.com/cosmicspork/tracon/issues/1129)) ([952b703](https://github.com/cosmicspork/tracon/commit/952b7039603b1e5f7a69d78480ee32379eb2a79c))
* **node,spa:** save the full conversation and scratchpad before each compaction or restart ([#1121](https://github.com/cosmicspork/tracon/issues/1121)) ([54452f8](https://github.com/cosmicspork/tracon/commit/54452f8455348b7cf033ac79bd9c8e2db620cab9))
* **node,spa:** show design proposals with show_work, labelled as proposals ([#1114](https://github.com/cosmicspork/tracon/issues/1114)) ([317a715](https://github.com/cosmicspork/tracon/commit/317a715f0a94a6e87263116374240de0a9cb01c4))
* **node,spa:** stage files sent with a prompt into the session's workspace ([#1113](https://github.com/cosmicspork/tracon/issues/1113)) ([16879a7](https://github.com/cosmicspork/tracon/commit/16879a71b4d652e1d43e3ed0158840cf8a3a18f6))
* **node,spa:** web_fetch on the node, deny by default, with readable refusals ([#1117](https://github.com/cosmicspork/tracon/issues/1117)) ([ddbba60](https://github.com/cosmicspork/tracon/commit/ddbba6049a116934db2bcfb0531b9deb56e6d373))
* **node:** build the default branch in the warm-up so checks start from its output ([#1115](https://github.com/cosmicspork/tracon/issues/1115)) ([f6ebf19](https://github.com/cosmicspork/tracon/commit/f6ebf192f8975b75c6544a45ad45e42adb668626))
* **node:** list a plugin's tools without starting it ([#1135](https://github.com/cosmicspork/tracon/issues/1135)) ([dfa47dd](https://github.com/cosmicspork/tracon/commit/dfa47dd775cc74f0f4779c594db72dbc66082542))
* **node:** run external harnesses' checks through the node with run_containers and check_run ([#1116](https://github.com/cosmicspork/tracon/issues/1116)) ([58d3a21](https://github.com/cosmicspork/tracon/commit/58d3a218d942e7921cc5c00e448d69e3602a6c7f))
* **spa:** review diff file filter, change stepping and viewed files per revision ([#1130](https://github.com/cosmicspork/tracon/issues/1130)) ([5aefcbe](https://github.com/cosmicspork/tracon/commit/5aefcbe8b14c28f7cc3b624e78e53846bce300f2))
* **spa:** side-by-side and unified review diff on CodeMirror's merge view ([#1108](https://github.com/cosmicspork/tracon/issues/1108)) ([8df4aaf](https://github.com/cosmicspork/tracon/commit/8df4aaf39516e9a30d74566a7da2a5697370424b))
* **spa:** update and roll back plugins from Settings › Plugins ([#1104](https://github.com/cosmicspork/tracon/issues/1104)) ([c6eb56d](https://github.com/cosmicspork/tracon/commit/c6eb56d609e1c104b713bb4a0b80c1af2fcca0ef))


### Bug Fixes

* **hub:** bound frame pages by bytes ([#1143](https://github.com/cosmicspork/tracon/issues/1143)) ([3075fbc](https://github.com/cosmicspork/tracon/commit/3075fbc02f91991df107d42de58d9da86f97782d))
* **hub:** log the binary's own target by default ([#1142](https://github.com/cosmicspork/tracon/issues/1142)) ([b6e0beb](https://github.com/cosmicspork/tracon/commit/b6e0bebf6544b7abc64f1a81a48734b1d0bbe61f))
* **mesh:** say why the hub is unreachable and retry a dropped GET once ([#1145](https://github.com/cosmicspork/tracon/issues/1145)) ([8b4fae5](https://github.com/cosmicspork/tracon/commit/8b4fae501e44e796b80e8b186289dca2a2440195))
* **mesh:** send snapshots only when changed and only where another node reads them ([#1144](https://github.com/cosmicspork/tracon/issues/1144)) ([abbf026](https://github.com/cosmicspork/tracon/commit/abbf026ebe3173bd1d480b6cd219af2c8f8673b6))
* **node,hub:** pin enrollment's first key handoff to the inviter and check the sender's membership on the hub ([#1120](https://github.com/cosmicspork/tracon/issues/1120)) ([c961907](https://github.com/cosmicspork/tracon/commit/c96190740664656dcb607c7aa454afbbd29e320b))
* **node,spa:** re-probe the model list after saving declared models or removing a provider ([#1112](https://github.com/cosmicspork/tracon/issues/1112)) ([30b2959](https://github.com/cosmicspork/tracon/commit/30b2959148b39c5a0eaa8d99021448a89d745875))
* **node,spa:** take harness versions from the verified bundle manifest, not a version pod ([#1110](https://github.com/cosmicspork/tracon/issues/1110)) ([3466354](https://github.com/cosmicspork/tracon/commit/34663545f49725ff7298f02ac2f56d8aa205331a))
* **node:** drop the removed version() from the remote_config test harness ([#1132](https://github.com/cosmicspork/tracon/issues/1132)) ([83720ca](https://github.com/cosmicspork/tracon/commit/83720ca7f7c8f49ddc30e9d21aa84721badda6a6))
* **node:** give a Kubernetes pool's pods the scale-up grace from the start ([#1106](https://github.com/cosmicspork/tracon/issues/1106)) ([7fa4615](https://github.com/cosmicspork/tracon/commit/7fa46157df9521117a96b9a85ab0561bc73dd93f))
* **node:** group plugin tools in the orientation by installed plugin ([#1109](https://github.com/cosmicspork/tracon/issues/1109)) ([1287686](https://github.com/cosmicspork/tracon/commit/1287686b00babb38091073514cee2da572a1043b))
* **node:** refuse a tool the channel does not offer before policy or a card ([#1074](https://github.com/cosmicspork/tracon/issues/1074)) ([8fecd37](https://github.com/cosmicspork/tracon/commit/8fecd37836c14edacc38c6422c35fad8134fa9be))
* **sandbox:** move the Ubuntu snapshot past the base image's packages ([#1141](https://github.com/cosmicspork/tracon/issues/1141)) ([347e20c](https://github.com/cosmicspork/tracon/commit/347e20c279b469f6d73b81e3a6703c3a89871cb9))


### Performance Improvements

* **spa:** keep large review diffs responsive ([#1131](https://github.com/cosmicspork/tracon/issues/1131)) ([018047e](https://github.com/cosmicspork/tracon/commit/018047e1b6fdcaf7a0d2a654d0cd16a5ebe56b0b))

## [0.59.0](https://github.com/cosmicspork/tracon/compare/v0.58.0...v0.59.0) (2026-11-22)


### ⚠ BREAKING CHANGES

* **node:** remove the node's last Jira and SQL code ([#1068](https://github.com/cosmicspork/tracon/issues/1068))

### Features

* **node,spa:** add doc_archive for agents, always asked like doc_delete ([#1065](https://github.com/cosmicspork/tracon/issues/1065)) ([51c80b7](https://github.com/cosmicspork/tracon/commit/51c80b7db6233b907f08c9ec1ded565bc3c149a7))


### Bug Fixes

* **node:** answer an unmatched /api or /mcp path with a 404 JSON error ([#1073](https://github.com/cosmicspork/tracon/issues/1073)) ([03d4ff9](https://github.com/cosmicspork/tracon/commit/03d4ff97d721f7f1cb1325611ae75b4a68a3604e))
* **node:** ask pr_merge only at the PR's current head and show it in full ([#1062](https://github.com/cosmicspork/tracon/issues/1062)) ([fa2b8fd](https://github.com/cosmicspork/tracon/commit/fa2b8fd315de84640e59c9992ac3cf80f751e73a))
* **node:** default the built-in providers to their current models ([#1060](https://github.com/cosmicspork/tracon/issues/1060)) ([c5fc597](https://github.com/cosmicspork/tracon/commit/c5fc597613a4c64494bc64f35c29e6cd7cf539c7))
* **node:** lend a plugin page's request only the binding its query selects ([#1069](https://github.com/cosmicspork/tracon/issues/1069)) ([250b55c](https://github.com/cosmicspork/tracon/commit/250b55cdb1605c1a3d088861ff6eddaf252a432d))
* **node:** list other releases' sandbox-base tags under gc --legacy ([#1066](https://github.com/cosmicspork/tracon/issues/1066)) ([c1c35fc](https://github.com/cosmicspork/tracon/commit/c1c35fcc45f85278c507dcd06f1ebc3b5a828f82))
* **node:** name operation_id and its pattern when a consequential call is refused ([#1061](https://github.com/cosmicspork/tracon/issues/1061)) ([6d613a6](https://github.com/cosmicspork/tracon/commit/6d613a6722ac5109d0c267783a1b265fdf527bb3))
* **node:** refuse a credential shadowed by an earlier one lent more freely ([#1067](https://github.com/cosmicspork/tracon/issues/1067)) ([cbafb4c](https://github.com/cosmicspork/tracon/commit/cbafb4c29bbb125800e537b62ac0045e1dff5876))
* **node:** split an oversized paragraph by line and cap chunks to the embed context ([#1063](https://github.com/cosmicspork/tracon/issues/1063)) ([62441bd](https://github.com/cosmicspork/tracon/commit/62441bd41f2c928f7b6271afaab1bc8c88961bef))


### Code Refactoring

* **node:** remove the node's last Jira and SQL code ([#1068](https://github.com/cosmicspork/tracon/issues/1068)) ([1b57418](https://github.com/cosmicspork/tracon/commit/1b57418e4d7ce740ec46f33f5b0cd1310e5c6b9a))

## [0.58.0](https://github.com/cosmicspork/tracon/compare/v0.57.0...v0.58.0) (2026-11-21)


### Features

* **node,spa:** show each publication step live on the Review page after Approve ([#1046](https://github.com/cosmicspork/tracon/issues/1046)) ([2cd3137](https://github.com/cosmicspork/tracon/commit/2cd31370fe5f2c248cb041469d7ef9c064dadde0))


### Bug Fixes

* **node,spa:** keep the approved preview on a decided plugin card and read its result as text ([#1044](https://github.com/cosmicspork/tracon/issues/1044)) ([a77bb14](https://github.com/cosmicspork/tracon/commit/a77bb14ecba4860d98296f365820861759ff38fe))
* **node,spa:** lend a plugin call only the binding its arguments select ([#1045](https://github.com/cosmicspork/tracon/issues/1045)) ([dd2ed88](https://github.com/cosmicspork/tracon/commit/dd2ed8809386dca790d2972bbd74ec9eea545f51))
* **node,spa:** show how an allowed call ended, and refuse a stale Allow up front ([#1047](https://github.com/cosmicspork/tracon/issues/1047)) ([e401e07](https://github.com/cosmicspork/tracon/commit/e401e07afcd78ec63cdaa3a2fcc694d823f43aa0))
* **node:** title a plugin call's card by its target and preview, not its JSON arguments ([#1043](https://github.com/cosmicspork/tracon/issues/1043)) ([13f67a6](https://github.com/cosmicspork/tracon/commit/13f67a663ac6d48aab3451dd4cd05458f47b59b5))
* **spa:** keep wide plugin preview tables on one line and let them scroll ([#1042](https://github.com/cosmicspork/tracon/issues/1042)) ([4b6b407](https://github.com/cosmicspork/tracon/commit/4b6b4071e8b813080b68d7346723b08c50e9a841))

## [0.57.0](https://github.com/cosmicspork/tracon/compare/v0.56.0...v0.57.0) (2026-11-20)


### Features

* **node,spa:** fork a session here or on another node, leaving the source running ([#1035](https://github.com/cosmicspork/tracon/issues/1035)) ([54dd9eb](https://github.com/cosmicspork/tracon/commit/54dd9ebbda0fdf730c144a00a6e5a150d93729f3))
* **node,spa:** move a session to another node with its branch history, chunked delivery and handover ([#1030](https://github.com/cosmicspork/tracon/issues/1030)) ([1f5e234](https://github.com/cosmicspork/tracon/commit/1f5e234b381ecb697a9fa01a4b51755b81f396c7))
* **node,spa:** require a shown preview before a plugin call can be allowed ([#1033](https://github.com/cosmicspork/tracon/issues/1033)) ([97821be](https://github.com/cosmicspork/tracon/commit/97821beccd1401b7d4f193dbea3f7356984cf844))
* **spa,node:** operator names that replicate, resolve and reach agents ([#1031](https://github.com/cosmicspork/tracon/issues/1031)) ([47683f5](https://github.com/cosmicspork/tracon/commit/47683f57237da12514bb35c9f94aa89cf2a232e0))
* **spa,node:** restart a node from Settings, and one Restart in the banner ([#1018](https://github.com/cosmicspork/tracon/issues/1018)) ([faddc06](https://github.com/cosmicspork/tracon/commit/faddc06c8bb78f134bab96f4ed00b2d6d91d5d21))


### Bug Fixes

* **node,spa:** make a remote session create idempotent and say when its outcome is unknown ([#1019](https://github.com/cosmicspork/tracon/issues/1019)) ([4a73e1f](https://github.com/cosmicspork/tracon/commit/4a73e1fd56feb908f17c20d66a4a74119bddfac6))
* **node:** don't wake a session for a decision it has nothing to act on ([#1017](https://github.com/cosmicspork/tracon/issues/1017)) ([f19e7de](https://github.com/cosmicspork/tracon/commit/f19e7de8331adb6b1c0fced2af5edcfec9a224b0))
* **node:** let an external caller draft its own review's change unasked ([#1014](https://github.com/cosmicspork/tracon/issues/1014)) ([f6f4bbe](https://github.com/cosmicspork/tracon/commit/f6f4bbe1b8fcf4d2f81c8fd1cc381e6cf461e04c))
* **node:** refuse resubmitting a rejected review early and say rejection is final ([#1015](https://github.com/cosmicspork/tracon/issues/1015)) ([cd268d4](https://github.com/cosmicspork/tracon/commit/cd268d4058b2e572737e9a7df7b7c10fbebb9c37))

## [0.56.0](https://github.com/cosmicspork/tracon/compare/v0.55.0...v0.56.0) (2026-11-20)


### ⚠ BREAKING CHANGES

* **node:** remove Jira from the node, consequential tools from the manifest, bundle v26 ([#1012](https://github.com/cosmicspork/tracon/issues/1012))
* **node:** SQL leaves the node for the sql-review plugin, policy bundle v25 ([#1003](https://github.com/cosmicspork/tracon/issues/1003))

### Features

* **kubernetes:** place sandbox and check pods off the node's machine ([#1010](https://github.com/cosmicspork/tracon/issues/1010)) ([d99d69d](https://github.com/cosmicspork/tracon/commit/d99d69d97f1ecd2bdf3c472f1cb9d938fcec9fcf))
* **node,spa:** per-plugin UI origin, operator API proxy and a Plugins section ([#1013](https://github.com/cosmicspork/tracon/issues/1013)) ([e3a731e](https://github.com/cosmicspork/tracon/commit/e3a731e61338f3c3861581cd84a07bf4ddaf2409))
* **node,spa:** preview an operator's edit before it can be allowed ([#1028](https://github.com/cosmicspork/tracon/issues/1028)) ([12a0ede](https://github.com/cosmicspork/tracon/commit/12a0ede56bfc337cfb5a2bcd6fadb95dff178a7f))
* **node,spa:** show how each plugin tool is answered in plugin ls and Settings ([#1027](https://github.com/cosmicspork/tracon/issues/1027)) ([4c75d0a](https://github.com/cosmicspork/tracon/commit/4c75d0a7d806ffab459a24b37d9e4fc170291e6c))
* **node:** broker plugin tools under policy ([#997](https://github.com/cosmicspork/tracon/issues/997)) ([eb8ba39](https://github.com/cosmicspork/tracon/commit/eb8ba39bf3b42d24367f8dca90bdd67213624752))
* **node:** count plugins in the data inventory ([#1022](https://github.com/cosmicspork/tracon/issues/1022)) ([423ec16](https://github.com/cosmicspork/tracon/commit/423ec167ca8f7ba56196c4b8b51010d46da0a43e))
* **node:** place a review's checks like sessions, DigitalOcean included ([#1011](https://github.com/cosmicspork/tracon/issues/1011)) ([bd1cb29](https://github.com/cosmicspork/tracon/commit/bd1cb2914ec5d9c9d05f2328028ec9c944278527))
* **node:** plugin previews and formats, staleness enforced at dispatch ([#1006](https://github.com/cosmicspork/tracon/issues/1006)) ([d25ea19](https://github.com/cosmicspork/tracon/commit/d25ea19c0d13873f0fc0d05999610dbd83ddaaba))
* **node:** plugin-to-node socket for approvals, notify and plugin-to-plugin calls ([#1020](https://github.com/cosmicspork/tracon/issues/1020)) ([9b4ca33](https://github.com/cosmicspork/tracon/commit/9b4ca3387c748484df9b0cc1f4ef65b976b334c4))
* **node:** queue a review's checks when resources are short, one at a time ([#1004](https://github.com/cosmicspork/tracon/issues/1004)) ([244785a](https://github.com/cosmicspork/tracon/commit/244785ae2415fcd0014a5cf77bee3ca6529e6ae8))
* **node:** remove Jira from the node, consequential tools from the manifest, bundle v26 ([#1012](https://github.com/cosmicspork/tracon/issues/1012)) ([02b683a](https://github.com/cosmicspork/tracon/commit/02b683a8ea7e57bf372ee0f183a98dd55c8a2858))
* **node:** search Jira for the workboard through the jira-review plugin ([#1005](https://github.com/cosmicspork/tracon/issues/1005)) ([83ea29f](https://github.com/cosmicspork/tracon/commit/83ea29f65333603e46c768a10d590742b7717116))
* **node:** SQL leaves the node for the sql-review plugin, policy bundle v25 ([#1003](https://github.com/cosmicspork/tracon/issues/1003)) ([c33603e](https://github.com/cosmicspork/tracon/commit/c33603e813296ebde7e203bb7efe5e2b8562f7ec))
* **spa:** render word diff cards ([#1025](https://github.com/cosmicspork/tracon/issues/1025)) ([ee32bfb](https://github.com/cosmicspork/tracon/commit/ee32bfb3f3b4883fba7830207b8d9fb359043597))


### Bug Fixes

* **attest:** follow bundle_url when an attestation leaves its bundle out ([#1023](https://github.com/cosmicspork/tracon/issues/1023)) ([34d9442](https://github.com/cosmicspork/tracon/commit/34d944294b24a7b5c629d0309b7aa15fac97705a))
* **node:** accept a *.domain egress entry in a plugin manifest ([#1016](https://github.com/cosmicspork/tracon/issues/1016)) ([3dbf5c1](https://github.com/cosmicspork/tracon/commit/3dbf5c1660c68217b791693c24706320242dd7bc))
* **node:** end plugin processes a node killed outright left running ([#1024](https://github.com/cosmicspork/tracon/issues/1024)) ([ee1a620](https://github.com/cosmicspork/tracon/commit/ee1a620236809a8b11baeba88e60da864bf2446a))
* **node:** keep a staged plugin build from being pruned by another add's offer ([#1021](https://github.com/cosmicspork/tracon/issues/1021)) ([6dad2f7](https://github.com/cosmicspork/tracon/commit/6dad2f74b06cd5335bd6fc46ac5c0db2a7cb0c09))
* **node:** run a review's checks on the snapshot's warm cache, not an empty one ([#1009](https://github.com/cosmicspork/tracon/issues/1009)) ([48b678a](https://github.com/cosmicspork/tracon/commit/48b678ab1447688ecbf9e16d2d22d364297d25a9))
* **node:** run an approved plugin call only on the build its card showed ([#1026](https://github.com/cosmicspork/tracon/issues/1026)) ([9c6e707](https://github.com/cosmicspork/tracon/commit/9c6e7070e7e2f3713b284077b0dbf71c2e93e5b0))

## [0.55.0](https://github.com/cosmicspork/tracon/compare/v0.54.0...v0.55.0) (2026-11-19)


### Features

* **node,spa:** make sandbox workspace syncs visible to the operator ([#990](https://github.com/cosmicspork/tracon/issues/990)) ([68008f4](https://github.com/cosmicspork/tracon/commit/68008f4e55eeafdf74ca3cd2716e6a6930d10f91))
* **node,spa:** show a session's open-turn token spend live ([#987](https://github.com/cosmicspork/tracon/issues/987)) ([5311dc7](https://github.com/cosmicspork/tracon/commit/5311dc7d090fe79d63ba4b565e53a19765396b69))
* **node,spa:** size DigitalOcean sandboxes by a memory floor, 2 GiB by default ([#989](https://github.com/cosmicspork/tracon/issues/989)) ([63a5883](https://github.com/cosmicspork/tracon/commit/63a5883cb2b267f15e11b61239c70c9dcd52a05d))
* **node:** tracon work start starts a plan or execute session on a task ([#986](https://github.com/cosmicspork/tracon/issues/986)) ([6a4982f](https://github.com/cosmicspork/tracon/commit/6a4982fe908be0bd392159d3883e29983495b386))
* **spa,node:** generated names like session-loving-bubble-21 in place of raw ids ([#992](https://github.com/cosmicspork/tracon/issues/992)) ([abcd510](https://github.com/cosmicspork/tracon/commit/abcd51003de88bde6c066b0f56ac1745718cc6bd))


### Bug Fixes

* **node,sandbox,spa:** relaunch or end a session whose harness dies mid-turn, never turn it again ([#991](https://github.com/cosmicspork/tracon/issues/991)) ([29c2fd1](https://github.com/cosmicspork/tracon/commit/29c2fd1b411f2da658966a68515af5e49ce55f75))
* **node,sandbox:** stop and clean up a sandbox sync that is given up ([#988](https://github.com/cosmicspork/tracon/issues/988)) ([39be993](https://github.com/cosmicspork/tracon/commit/39be9937f2d70ff0f7cce565ab6ad44d951cfc6a))
* **node:** keep DigitalOcean templates sessions start from, and forget one that is gone ([#994](https://github.com/cosmicspork/tracon/issues/994)) ([15aef41](https://github.com/cosmicspork/tracon/commit/15aef41d4c408732bde6409d828eba8b4da7db6b))
* **node:** keep the provider summary peers see when the boundary is re-checked ([#996](https://github.com/cosmicspork/tracon/issues/996)) ([9c9aa4e](https://github.com/cosmicspork/tracon/commit/9c9aa4e1e7a72a7d71a79d9bf8659bf7a7858ab6))
* **node:** never bring a placement card back to its session as a decision ([#983](https://github.com/cosmicspork/tracon/issues/983)) ([bf53ae8](https://github.com/cosmicspork/tracon/commit/bf53ae8499590bc92580ac0d4605e42e6b6e0bec))
* **node:** refuse unknown fields on POST /api/sessions and /api/compose ([#985](https://github.com/cosmicspork/tracon/issues/985)) ([886f8ac](https://github.com/cosmicspork/tracon/commit/886f8ac63d839113c584980c89f4549132c6364c))
* **node:** size report_issue limits to the published GitHub issue body, in characters, stated in the schema ([#984](https://github.com/cosmicspork/tracon/issues/984)) ([7ad6b69](https://github.com/cosmicspork/tracon/commit/7ad6b6997fa1e6c30b7b3b90313cee02847f559c))

## [0.54.0](https://github.com/cosmicspork/tracon/compare/v0.53.0...v0.54.0) (2026-11-18)


### Features

* **node:** supervise plugin processes on the host ([#982](https://github.com/cosmicspork/tracon/issues/982)) ([a15b8e9](https://github.com/cosmicspork/tracon/commit/a15b8e92c5cc14e888454d05e7b28442ef0c16c2))


### Bug Fixes

* resend a tree cut off mid-send, and keep the running row's timer steady ([#971](https://github.com/cosmicspork/tracon/issues/971)) ([22f0c7a](https://github.com/cosmicspork/tracon/commit/22f0c7a51c92e41345ec1f7f3d7163fe922a04de))
* **spa:** clear load errors when the stream first opens after an outage ([#969](https://github.com/cosmicspork/tracon/issues/969)) ([b6c6e3b](https://github.com/cosmicspork/tracon/commit/b6c6e3b769a1ae544dd6fabcd3e9fc446310ca40))

## [0.53.0](https://github.com/cosmicspork/tracon/compare/v0.52.0...v0.53.0) (2026-11-18)


### Features

* **node:** Kubernetes placement counts cluster capacity, and an unschedulable pod overflows or fails clearly ([#966](https://github.com/cosmicspork/tracon/issues/966)) ([09a422d](https://github.com/cosmicspork/tracon/commit/09a422dfaf9bd6cd9a1a4b28ea46fd6a3762beda))
* **node:** plugin manifest, fetch and install store ([#949](https://github.com/cosmicspork/tracon/issues/949)) ([fd3f44c](https://github.com/cosmicspork/tracon/commit/fd3f44ca4302524060d7b55429d3240a2a1d3877))
* **node:** publish a review straight to its base branch ([#965](https://github.com/cosmicspork/tracon/issues/965)) ([3d32a6c](https://github.com/cosmicspork/tracon/commit/3d32a6c4a81c1a680bcfa334a60eceb59ebed788))
* **node:** scheduled runtime-storage sweep that archives old ended sessions ([#961](https://github.com/cosmicspork/tracon/issues/961)) ([7a44a49](https://github.com/cosmicspork/tracon/commit/7a44a494e0b119237b3e7d5fe5a76033de0bd912))
* **node:** sign in again on an expired sign-in, and sessions wait for it ([#968](https://github.com/cosmicspork/tracon/issues/968)) ([26ba112](https://github.com/cosmicspork/tracon/commit/26ba112c1dce69da1d20ee428be828654a4619e1))
* **review:** optional "Generated details" mode with an operator-written opener ([#962](https://github.com/cosmicspork/tracon/issues/962)) ([01edbe4](https://github.com/cosmicspork/tracon/commit/01edbe4a1fa66a8cf735f76fc17e37cbbe524dbb))
* **spa:** scan a QR code from Settings to approve a device sign-in ([#964](https://github.com/cosmicspork/tracon/issues/964)) ([45c5911](https://github.com/cosmicspork/tracon/commit/45c5911a74e22a91dcccf82f8a366ca9814e2373))


### Bug Fixes

* **desktop:** count only this node's own work before restarting it after an app update ([#955](https://github.com/cosmicspork/tracon/issues/955)) ([8f3f30e](https://github.com/cosmicspork/tracon/commit/8f3f30e2076c243d1b4a879f9545f32ba8930b2c))
* **dev:** count only this node's sessions before node-swap stops it ([#948](https://github.com/cosmicspork/tracon/issues/948)) ([26738a6](https://github.com/cosmicspork/tracon/commit/26738a60832cece4c7cfaa3e4fd0c9611f9494c0))
* **digitalocean:** give a build-only repository its image's template ([#956](https://github.com/cosmicspork/tracon/issues/956)) ([a3b7da5](https://github.com/cosmicspork/tracon/commit/a3b7da592adc3e7a20d453759cc59c15cfc9b4f0))
* **node:** gc removes served bundle tars of earlier versions ([#957](https://github.com/cosmicspork/tracon/issues/957)) ([f8aed72](https://github.com/cosmicspork/tracon/commit/f8aed72549d9ade710f4db8f2d4d271f5a19a03b))
* **node:** placement's local_limit counts sessions still starting ([#963](https://github.com/cosmicspork/tracon/issues/963)) ([b547aa0](https://github.com/cosmicspork/tracon/commit/b547aa0b357569057d7e9c825056f691557cab94))
* **node:** renew a shared sign-in from one holder, recover a stale copy from a peer ([#967](https://github.com/cosmicspork/tracon/issues/967)) ([6bc9d8b](https://github.com/cosmicspork/tracon/commit/6bc9d8bcc5b1fcb2ba388f6bb5a21924e9617592))
* **node:** run fetch_branch in the live session sandbox, and stop it deadlocking on its own lock ([#959](https://github.com/cosmicspork/tracon/issues/959)) ([f6e35b4](https://github.com/cosmicspork/tracon/commit/f6e35b43e1bbff875b45894bdb5329e610b290b4))
* **node:** serve before fetching release bundles at startup ([#958](https://github.com/cosmicspork/tracon/issues/958)) ([a34c189](https://github.com/cosmicspork/tracon/commit/a34c189817c904b94c6accc9f57bc989175f7346))
* **node:** start a session on an empty repository as an orphan branch ([#960](https://github.com/cosmicspork/tracon/issues/960)) ([7f71c04](https://github.com/cosmicspork/tracon/commit/7f71c04d3f6ac341aefe17a876a905d950d485bb))

## [0.52.0](https://github.com/cosmicspork/tracon/compare/v0.51.2...v0.52.0) (2026-11-17)


### Features

* **node:** track DigitalOcean sandbox cost beside model cost, with a daily infra spend limit ([#945](https://github.com/cosmicspork/tracon/issues/945)) ([c5d3ce5](https://github.com/cosmicspork/tracon/commit/c5d3ce59b36787510488c2cd28aa32c6a5a37309))


### Bug Fixes

* **spa:** stop a tool run's calls flashing on screen before the fold takes them ([#943](https://github.com/cosmicspork/tracon/issues/943)) ([6433c7f](https://github.com/cosmicspork/tracon/commit/6433c7f7d9051699e39eb5bd670d605292c739cf))

## [0.51.2](https://github.com/cosmicspork/tracon/compare/v0.51.1...v0.51.2) (2026-11-13)


### Bug Fixes

* **cli:** ask the serving node to run check-boundary when it holds the Kubernetes sandbox port ([#903](https://github.com/cosmicspork/tracon/issues/903)) ([bd7e2f9](https://github.com/cosmicspork/tracon/commit/bd7e2f9f8615827234bf5a001ea729eb90334ea0))
* **cli:** resolve the node from the state dir and check its identity before writing ([#898](https://github.com/cosmicspork/tracon/issues/898)) ([47ba1c1](https://github.com/cosmicspork/tracon/commit/47ba1c13c6e20c1fd8b7e0397f4f32d64fa26a2a))
* **node:** archive-legacy lists only this node's workspaces and the harnesses it archived ([#906](https://github.com/cosmicspork/tracon/issues/906)) ([c2164f4](https://github.com/cosmicspork/tracon/commit/c2164f497ffc40ec25bf9489a99c0eb105c3edaa))
* **node:** cap an update to an open change by what it adds ([#896](https://github.com/cosmicspork/tracon/issues/896)) ([307564f](https://github.com/cosmicspork/tracon/commit/307564f0a88746d6ff5b3df40e93e15e6d503030))
* **node:** let pipeline_run pass GitLab spec:inputs ([#894](https://github.com/cosmicspork/tracon/issues/894)) ([64d3d68](https://github.com/cosmicspork/tracon/commit/64d3d68cf868ee16711d6a8f8e0b5603174983f4))
* **node:** let submit_review's note and commit message mention a push ([#897](https://github.com/cosmicspork/tracon/issues/897)) ([ad62330](https://github.com/cosmicspork/tracon/commit/ad623309097953ab2e3cd28d0249a8f5cb760f3a))
* **node:** mount only the harness state directory in Kubernetes sandboxes, not the whole home ([#902](https://github.com/cosmicspork/tracon/issues/902)) ([fc2a48f](https://github.com/cosmicspork/tracon/commit/fc2a48f889553ac0139a5d0e4a7f17c92552b1ed))
* **node:** refuse an approval-gated call missing a required argument before asking ([#899](https://github.com/cosmicspork/tracon/issues/899)) ([f2b8fbf](https://github.com/cosmicspork/tracon/commit/f2b8fbf793a79d0a2627133e0b44a23bbd9dc92f))
* **node:** say why a repository build never started instead of hanging ([#904](https://github.com/cosmicspork/tracon/issues/904)) ([816a18d](https://github.com/cosmicspork/tracon/commit/816a18dca1101cdf8f3ce3059e1a534a246a5c5e))
* **node:** ship the working agreements as v24 so doc_edit on notes is unattended ([#900](https://github.com/cosmicspork/tracon/issues/900)) ([8468c93](https://github.com/cosmicspork/tracon/commit/8468c93c23b3383c5b7d6f485aacf5bd791b6075))
* **node:** wait for the kubelet's image digest before reading a Kubernetes sandbox's identity ([#901](https://github.com/cosmicspork/tracon/issues/901)) ([7f0b8b3](https://github.com/cosmicspork/tracon/commit/7f0b8b34b7cbc07c8ef9e98d1d28ffc5e85c58fc))
* **sandbox:** end a run when its sandbox closes after a shutdown, without a WARN ([#905](https://github.com/cosmicspork/tracon/issues/905)) ([b030ca2](https://github.com/cosmicspork/tracon/commit/b030ca246cb731f0dc736174e8f0695aab77b7d6))

## [0.51.1](https://github.com/cosmicspork/tracon/compare/v0.51.0...v0.51.1) (2026-11-12)


### Bug Fixes

* **kubernetes:** keep building when the registry is at its repository limit ([#893](https://github.com/cosmicspork/tracon/issues/893)) ([6080e3c](https://github.com/cosmicspork/tracon/commit/6080e3c2e0c127cc2c9dcbf0f49346687b115523))

## [0.51.0](https://github.com/cosmicspork/tracon/compare/v0.50.0...v0.51.0) (2026-11-12)


### ⚠ BREAKING CHANGES

* **node:** retire image-only services ([#891](https://github.com/cosmicspork/tracon/issues/891))
* retire the layered harness images ([#890](https://github.com/cosmicspork/tracon/issues/890))
* **node:** run Kubernetes over the sandbox protocol only ([#886](https://github.com/cosmicspork/tracon/issues/886))

### Features

* **digitalocean:** run sessions and build templates on a Kubernetes node ([#884](https://github.com/cosmicspork/tracon/issues/884)) ([b9f4c4d](https://github.com/cosmicspork/tracon/commit/b9f4c4d546909914da1d3303e7d10bbadb05af7c))
* **kubernetes:** run catalogue services in the sandbox ([#889](https://github.com/cosmicspork/tracon/issues/889)) ([b85b0f0](https://github.com/cosmicspork/tracon/commit/b85b0f083443751f5b2a266a0e12cc4c08cebc20))
* **node:** retire image-only services ([#891](https://github.com/cosmicspork/tracon/issues/891)) ([16dfca9](https://github.com/cosmicspork/tracon/commit/16dfca9b4e23165ef1a8b9fbd4ca8f0ed0fa910b))
* **node:** run Kubernetes over the sandbox protocol only ([#886](https://github.com/cosmicspork/tracon/issues/886)) ([33d6b28](https://github.com/cosmicspork/tracon/commit/33d6b28819923f2ea1f56de02217014a0556cf86))


### Code Refactoring

* retire the layered harness images ([#890](https://github.com/cosmicspork/tracon/issues/890)) ([9761c84](https://github.com/cosmicspork/tracon/commit/9761c84b4ce201ce0fd5fc6f13a41bc79c71e641))

## [0.50.0](https://github.com/cosmicspork/tracon/compare/v0.49.0...v0.50.0) (2026-11-11)


### ⚠ BREAKING CHANGES

* **node:** run Podman over the sandbox protocol only ([#872](https://github.com/cosmicspork/tracon/issues/872))
* **node:** run a Mac on Apple Containerization only ([#871](https://github.com/cosmicspork/tracon/issues/871))
* **node:** run Podman sandboxes over the protocol by default ([#864](https://github.com/cosmicspork/tracon/issues/864))

### Features

* **digitalocean:** run as uid 65532, run services, show the provider in Settings ([#867](https://github.com/cosmicspork/tracon/issues/867)) ([21e5a0a](https://github.com/cosmicspork/tracon/commit/21e5a0aaa543f5f8d451c4d3c38278689facb5ec))
* **digitalocean:** share templates between nodes by a portable key ([#875](https://github.com/cosmicspork/tracon/issues/875)) ([2d5a738](https://github.com/cosmicspork/tracon/commit/2d5a7382ca3d4a8fc275446fc5506b7aae30a42e))
* **kubernetes:** build steps and prepared snapshots on the stock base ([#866](https://github.com/cosmicspork/tracon/issues/866)) ([455ddb1](https://github.com/cosmicspork/tracon/commit/455ddb1dc5c50d5c0cb476c5c299566ac9170fc9))
* **kubernetes:** tell two nodes in one namespace apart and probe the provider ([#865](https://github.com/cosmicspork/tracon/issues/865)) ([71bdc11](https://github.com/cosmicspork/tracon/commit/71bdc11f4203beacb2516c27b0cac5a8b3ed134a))
* **node:** run a Mac on Apple Containerization only ([#871](https://github.com/cosmicspork/tracon/issues/871)) ([1237e01](https://github.com/cosmicspork/tracon/commit/1237e015d4c042c07fea4e50018b573c60d896ee))
* **node:** run Podman over the sandbox protocol only ([#872](https://github.com/cosmicspork/tracon/issues/872)) ([54381ed](https://github.com/cosmicspork/tracon/commit/54381ed8317735d0981fe1e1a69601dc0ce070d0))
* **node:** run Podman sandboxes over the protocol by default ([#864](https://github.com/cosmicspork/tracon/issues/864)) ([f003f60](https://github.com/cosmicspork/tracon/commit/f003f60d0a3241fb3c9abf70b7b3e885c371640f))


### Bug Fixes

* **digitalocean:** default base_template to coding-base ([#860](https://github.com/cosmicspork/tracon/issues/860)) ([ea39d04](https://github.com/cosmicspork/tracon/commit/ea39d0407f3cac410deac1628c4b47eeb28cdcdd))
* **digitalocean:** give the harness the node's proxy, not the runtime's ([#863](https://github.com/cosmicspork/tracon/issues/863)) ([15ab37d](https://github.com/cosmicspork/tracon/commit/15ab37db2e1d5a8ba90c3ff935ed9e10327dcf3e))
* **digitalocean:** read an absent manifest harness as none ([#870](https://github.com/cosmicspork/tracon/issues/870)) ([c151b08](https://github.com/cosmicspork/tracon/commit/c151b086c3a1843a4213d833355b63e7b1ceacfc))
* **digitalocean:** report the image a session's template was made from ([#873](https://github.com/cosmicspork/tracon/issues/873)) ([182824c](https://github.com/cosmicspork/tracon/commit/182824c0591570b2eff513120ac331f59d28179e))
* **node:** carry a session on in the image its kept sandbox runs ([#859](https://github.com/cosmicspork/tracon/issues/859)) ([59506f1](https://github.com/cosmicspork/tracon/commit/59506f1861233f533eb0ad2e3f27fb5e8bcef744))
* stop parallel test races in settings and loop, and an identity seed race ([#861](https://github.com/cosmicspork/tracon/issues/861)) ([74c94e1](https://github.com/cosmicspork/tracon/commit/74c94e1f62234d4da3278f47267d5699ac4ea057))

## [0.49.0](https://github.com/cosmicspork/tracon/compare/v0.48.1...v0.49.0) (2026-11-10)


### Features

* **relay:** reach a node's sandboxes through the hub's own URL ([#857](https://github.com/cosmicspork/tracon/issues/857)) ([61eba2a](https://github.com/cosmicspork/tracon/commit/61eba2a4a604544fbc14403cab25a83b18fa9b48))


### Bug Fixes

* **node:** tag each repository image build uniquely ([#854](https://github.com/cosmicspork/tracon/issues/854)) ([1760d77](https://github.com/cosmicspork/tracon/commit/1760d7711caa38d3fefdd0bbac6abc3596b67773))

## [0.48.1](https://github.com/cosmicspork/tracon/compare/v0.48.0...v0.48.1) (2026-11-10)


### Bug Fixes

* **config:** show a long list cut short in a confirmation instead of refusing it ([#851](https://github.com/cosmicspork/tracon/issues/851)) ([92371ea](https://github.com/cosmicspork/tracon/commit/92371eaabd9930435dfc735ef660f924d7e40c5d))
* **gc:** remove leftover transfer containers and sweep images to a fixpoint ([#850](https://github.com/cosmicspork/tracon/issues/850)) ([d6fbf9c](https://github.com/cosmicspork/tracon/commit/d6fbf9c9baaf65772fd0cde379b2c4d10f2006e1))
* **node:** keep left sandboxes out of tracon.service's cgroup ([#849](https://github.com/cosmicspork/tracon/issues/849)) ([0d5787e](https://github.com/cosmicspork/tracon/commit/0d5787e355f78100f088c870e190826f3dc138e1))
* **node:** key a repository's snapshot only on the pinned sandbox base ([#848](https://github.com/cosmicspork/tracon/issues/848)) ([ff56417](https://github.com/cosmicspork/tracon/commit/ff5641752be4c9588598584064c4ab3640625072))
* **node:** run build steps with HOME=/root ([#847](https://github.com/cosmicspork/tracon/issues/847)) ([7016988](https://github.com/cosmicspork/tracon/commit/7016988560ea5dbfea7dde6a84a86d8e51b1e583))

## [0.48.0](https://github.com/cosmicspork/tracon/compare/v0.47.0...v0.48.0) (2026-11-09)


### Features

* **gc:** sweep Apple's image store by class and stop the builder VM after builds ([#837](https://github.com/cosmicspork/tracon/issues/837)) ([5d4f99d](https://github.com/cosmicspork/tracon/commit/5d4f99d8b69e9ace7da2a1eeb958f93cee8ea3e7))

## [0.47.0](https://github.com/cosmicspork/tracon/compare/v0.46.0...v0.47.0) (2026-11-03)


### Features

* **apple:** hold build steps to their egress, and fail fast on a missing local image ([#827](https://github.com/cosmicspork/tracon/issues/827)) ([d8e2d1e](https://github.com/cosmicspork/tracon/commit/d8e2d1ecbe0b65ca9fa0fa5ee100f0dc6e34b26d))
* **gc:** label the images a node makes and sweep them by class on Podman ([#830](https://github.com/cosmicspork/tracon/issues/830)) ([64e8898](https://github.com/cosmicspork/tracon/commit/64e88984addf8d9bf07449f8ff254ce5fa74697e))
* **images:** build a repository's sandbox image from root steps on the stock base ([#825](https://github.com/cosmicspork/tracon/issues/825)) ([9e1812f](https://github.com/cosmicspork/tracon/commit/9e1812f1c571321ab33807b7b14a61a61254072d))
* **sandbox:** a run survives a dropped connection, with a node identity that survives restarts ([#832](https://github.com/cosmicspork/tracon/issues/832)) ([0477686](https://github.com/cosmicspork/tracon/commit/0477686875c23491e21e34690bf31cc40948f26a))
* **sandbox:** carry a session on in the sandbox the node left running when it restarted ([#833](https://github.com/cosmicspork/tracon/issues/833)) ([ae6af91](https://github.com/cosmicspork/tracon/commit/ae6af9135ce4e8c8fce81a42f4b28a3d91b25115))
* **services:** fetch the release's browser bundle for bundle = "release" ([#829](https://github.com/cosmicspork/tracon/issues/829)) ([1ccd9bc](https://github.com/cosmicspork/tracon/commit/1ccd9bcb121d5ac6e2621d6c8b06a815774ddd82))


### Bug Fixes

* **images:** build each repository image once at a time, and never pull a missing local image ([#826](https://github.com/cosmicspork/tracon/issues/826)) ([7c61ff3](https://github.com/cosmicspork/tracon/commit/7c61ff3088099a871d8f0f2a97e6e75d91a22e0a))
* **images:** pin the sandbox base by the host architecture's manifest, and pull only it ([#828](https://github.com/cosmicspork/tracon/issues/828)) ([cadfda7](https://github.com/cosmicspork/tracon/commit/cadfda7e4b6a96792eb1e08a1485e8a55c279c82))
* **sandbox:** keep links in prepared trees, and fail a preparation whose take-back fails ([#823](https://github.com/cosmicspork/tracon/issues/823)) ([b5cf6f4](https://github.com/cosmicspork/tracon/commit/b5cf6f42fca3c1bce104872414cff9f046d08feb))
* **sandbox:** refuse repository images not on the stock base, and give the sandbox its home ([#821](https://github.com/cosmicspork/tracon/issues/821)) ([7a066a8](https://github.com/cosmicspork/tracon/commit/7a066a8fc87c97a3673d2368c70c64a5db8a9f21))
* **sandbox:** retire the gateway under tunnels, and report what a session and its services really run ([#822](https://github.com/cosmicspork/tracon/issues/822)) ([5459081](https://github.com/cosmicspork/tracon/commit/545908160d400cc44d3692ea6a26ecbf35410a59))
* **sessions:** reopen keeps the session's model, and ToolSearch counts as a read ([#820](https://github.com/cosmicspork/tracon/issues/820)) ([94d4047](https://github.com/cosmicspork/tracon/commit/94d40475626f41d5722a832bfef16c5dc0e4ed16))


### Performance Improvements

* **sandbox:** skip prepare at the snapshot's commit, and send /work over the snapshot's own ([#831](https://github.com/cosmicspork/tracon/issues/831)) ([b1ef5a3](https://github.com/cosmicspork/tracon/commit/b1ef5a3eaec8c5477950e31e1461676bf22cb664))

## [0.46.0](https://github.com/cosmicspork/tracon/compare/v0.45.0...v0.46.0) (2026-11-03)


### Features

* **apple:** prepare a repository once and start its runs from a container commit ([#815](https://github.com/cosmicspork/tracon/issues/815)) ([2593fe0](https://github.com/cosmicspork/tracon/commit/2593fe08fdc3999e8fbc3792506ceeab49714d23))
* **apple:** run a Mac node's sessions in Apple Containerization VMs ([#813](https://github.com/cosmicspork/tracon/issues/813)) ([1743942](https://github.com/cosmicspork/tracon/commit/1743942471da6e4cdea37e8e87dc41dc00e7820a))

## [0.45.0](https://github.com/cosmicspork/tracon/compare/v0.44.0...v0.45.0) (2026-11-03)


### Features

* **agent:** compact a tracon-agent session on request ([#796](https://github.com/cosmicspork/tracon/issues/796)) ([3d70443](https://github.com/cosmicspork/tracon/commit/3d70443626c8b922b580a2697b3be4fffc216ff3))
* **approvals:** bind answers to the arguments read and audit each session's calls ([#784](https://github.com/cosmicspork/tracon/issues/784)) ([7fda927](https://github.com/cosmicspork/tracon/commit/7fda927600c64553e0826756d345f80f4a84658a))
* **approvals:** show a held issue_update against the issue as it is now ([#768](https://github.com/cosmicspork/tracon/issues/768)) ([6f100fc](https://github.com/cosmicspork/tracon/commit/6f100fcaccc668465a45b6d709ad46e0a48cffc8))
* **boundary:** set up the boundary itself at start and drop the setup button ([#779](https://github.com/cosmicspork/tracon/issues/779)) ([3154511](https://github.com/cosmicspork/tracon/commit/3154511cfefdcc526b8caaa66777c4ca87059e95))
* **do-harness:** add a DigitalOcean Harness Runtime API client ([#782](https://github.com/cosmicspork/tracon/issues/782)) ([859ee75](https://github.com/cosmicspork/tracon/commit/859ee7550397b2cd4cbdfedcc38b5cc3b79e65d6))
* **gateway:** attach declared credentials to upstream requests ([#786](https://github.com/cosmicspork/tracon/issues/786)) ([1b1be2c](https://github.com/cosmicspork/tracon/commit/1b1be2cb055e060b594bf79495b3b7e70a6ab0ea))
* **hub:** relay sandbox TLS to a node by SNI over its outbound connection ([#785](https://github.com/cosmicspork/tracon/issues/785)) ([0caa956](https://github.com/cosmicspork/tracon/commit/0caa9566b9fc7558d661dece94a6889d632ddd71))
* **images:** mount the harness bundle and prepare once, then fork ([#809](https://github.com/cosmicspork/tracon/issues/809)) ([eae371c](https://github.com/cosmicspork/tracon/commit/eae371c690d1666769252fecc655f67d4d0e2ba9))
* **jira:** add add_labels and remove_labels to issue_update ([#766](https://github.com/cosmicspork/tracon/issues/766)) ([aaccb13](https://github.com/cosmicspork/tracon/commit/aaccb13be0cbbd890273d58a786613f14c052ba7))
* **jira:** add issue_link to link two issues through the broker ([#767](https://github.com/cosmicspork/tracon/issues/767)) ([a7643ab](https://github.com/cosmicspork/tracon/commit/a7643abe90cffe0189a61ce9b2dda1a9b74e917c))
* **jira:** create a related set of issues under one approval ([#790](https://github.com/cosmicspork/tracon/issues/790)) ([fc01420](https://github.com/cosmicspork/tracon/commit/fc0142008c2d30ab506257558bb09212b6be4b26))
* **kube:** label harness pods by kind, sizing, repo, channel, harness and phase ([#791](https://github.com/cosmicspork/tracon/issues/791)) ([e8ac475](https://github.com/cosmicspork/tracon/commit/e8ac475bdc6ee8536537c5be1285c2d57b64b79c))
* **kube:** run Kubernetes sessions over the sandbox protocol ([#810](https://github.com/cosmicspork/tracon/issues/810)) ([c7664ac](https://github.com/cosmicspork/tracon/commit/c7664acf194fe89962c2f648af04c66812d4d7d5))
* **mcp:** fetch_branch brings any origin branch up to date in a session's workspace ([#797](https://github.com/cosmicspork/tracon/issues/797)) ([bf9e3cc](https://github.com/cosmicspork/tracon/commit/bf9e3cc6950e81abab32f898c40c50005d53087f))
* **mcp:** offer upstream MCP servers' tools behind policy ([#780](https://github.com/cosmicspork/tracon/issues/780)) ([78f82c3](https://github.com/cosmicspork/tracon/commit/78f82c30b579b2783deabdf635e20dd731a0d820))
* **metrics:** serve a Prometheus /metrics endpoint on [metrics] listen ([#793](https://github.com/cosmicspork/tracon/issues/793)) ([61761ff](https://github.com/cosmicspork/tracon/commit/61761ff18757b5cd60ea42651332c74b5daf1aad))
* **provider:** add sandbox providers, capabilities and placement ([#783](https://github.com/cosmicspork/tracon/issues/783)) ([38de204](https://github.com/cosmicspork/tracon/commit/38de20463dde217167020f0b2aaa2fbd95cc4116))
* **provider:** Apple Containerization provider and `tracon sandbox probe` ([#802](https://github.com/cosmicspork/tracon/issues/802)) ([61f10bd](https://github.com/cosmicspork/tracon/commit/61f10bd68953ebdf14e1d67a2865605c2a55bb90))
* **provider:** place sessions on DigitalOcean Harness Runtime ([#811](https://github.com/cosmicspork/tracon/issues/811)) ([8d522cf](https://github.com/cosmicspork/tracon/commit/8d522cfc7aa75b608c98a2bb0119c1328ce79f87))
* **review:** agents draft their review's change unasked and a new revision drafts it ([#799](https://github.com/cosmicspork/tracon/issues/799)) ([b8cb471](https://github.com/cosmicspork/tracon/commit/b8cb471c8fdd594d692aac0bd42904ff8d3426c5))
* **review:** publish marks a draft ready and only an approval makes one mergeable ([#798](https://github.com/cosmicspork/tracon/issues/798)) ([ed1db98](https://github.com/cosmicspork/tracon/commit/ed1db988e4f95870909569de4b613479f017027d))
* **review:** the review page says why a change is a draft and marks it ready or back ([#800](https://github.com/cosmicspork/tracon/issues/800)) ([ba4bab9](https://github.com/cosmicspork/tracon/commit/ba4bab9a99e8e0e1145e8361190e4fd6d0bce46c))
* **runner:** move workspaces and harness state over the sandbox protocol ([#807](https://github.com/cosmicspork/tracon/issues/807)) ([b139a87](https://github.com/cosmicspork/tracon/commit/b139a8720fa8fbd59cdfd14c63bc931a9c6b7092))
* **runner:** move workspaces and harness state over the sandbox protocol ([#807](https://github.com/cosmicspork/tracon/issues/807)) ([681c165](https://github.com/cosmicspork/tracon/commit/681c1657da8057b88a60990c39e1283ebe290b2b))
* **runner:** reach the gateways through sandbox tunnels ([#806](https://github.com/cosmicspork/tracon/issues/806)) ([badd645](https://github.com/cosmicspork/tracon/commit/badd645ca1211c2b6d921b90c74c8034e3224092))
* **runner:** run Podman sessions over the sandbox protocol ([#804](https://github.com/cosmicspork/tracon/issues/804)) ([1ec8e62](https://github.com/cosmicspork/tracon/commit/1ec8e6261e5ebe2df715d3aa40015592ad58efa6))
* **sandbox:** add a stock multi-arch base image and the harness bundle ([#781](https://github.com/cosmicspork/tracon/issues/781)) ([b7e842b](https://github.com/cosmicspork/tracon/commit/b7e842b9433a29d03c64f50c40d9d391dff4a8b9))
* **sandbox:** add tracon-sandbox and its protocol client ([#777](https://github.com/cosmicspork/tracon/issues/777)) ([eea3792](https://github.com/cosmicspork/tracon/commit/eea3792e4b224cf8b6150b33a72785f06f6a01ef))
* **services:** run session services under tracon-sandbox ([#808](https://github.com/cosmicspork/tracon/issues/808)) ([8a136e5](https://github.com/cosmicspork/tracon/commit/8a136e5d9c5112ee38df7409e98b2f2d697d63fa))
* **session:** show a compaction while it runs ([#794](https://github.com/cosmicspork/tracon/issues/794)) ([140cbe0](https://github.com/cosmicspork/tracon/commit/140cbe08363be065c6316fbeb77d967a954874dc))


### Bug Fixes

* **boundary:** name the harness-state volume and probe per node ([#805](https://github.com/cosmicspork/tracon/issues/805)) ([3220815](https://github.com/cosmicspork/tracon/commit/322081565a46261b63a4836fe21a1637b90888ec))
* build main again after [#791](https://github.com/cosmicspork/tracon/issues/791), [#797](https://github.com/cosmicspork/tracon/issues/797) and [#798](https://github.com/cosmicspork/tracon/issues/798) crossed ([#801](https://github.com/cosmicspork/tracon/issues/801)) ([f340926](https://github.com/cosmicspork/tracon/commit/f340926d89059279b41bbabb07f4afb170a1fb57))
* **kube:** report a pod refused for capacity as a classified refusal ([#792](https://github.com/cosmicspork/tracon/issues/792)) ([1cbdccf](https://github.com/cosmicspork/tracon/commit/1cbdccfff18883a206301de0691d79ec6ad4735a))
* **session:** count a Claude compaction's tokens instead of reporting zero ([#795](https://github.com/cosmicspork/tracon/issues/795)) ([e14dcc4](https://github.com/cosmicspork/tracon/commit/e14dcc44ecc26e5167fe8e9f08c250cf62ab3909))

## [0.44.0](https://github.com/cosmicspork/tracon/compare/v0.43.0...v0.44.0) (2026-10-31)


### Features

* **jira:** return labels, parent, issue links and subtasks from issue ([#744](https://github.com/cosmicspork/tracon/issues/744)) ([bfbf0b2](https://github.com/cosmicspork/tracon/commit/bfbf0b2633de2b359b49fb2d5b6c8c692951931a))
* **mcp:** add doc_edit, which changes a document by exact-match replacements ([#756](https://github.com/cosmicspork/tracon/issues/756)) ([241e785](https://github.com/cosmicspork/tracon/commit/241e785c8f5254b3518ee26f091b83c53374efc5))
* **mcp:** let an external lane that declares a longer client timeout wait longer ([#764](https://github.com/cosmicspork/tracon/issues/764)) ([d75b9a0](https://github.com/cosmicspork/tracon/commit/d75b9a0e995d74c81a3c39c556fc86d309125d9f))
* **mcp:** let pipeline_wait and run_wait wait until finished or a job fails ([#755](https://github.com/cosmicspork/tracon/issues/755)) ([704fc77](https://github.com/cosmicspork/tracon/commit/704fc77873224394bb68f2df86ff21618ade1687))
* **review:** start a peer-owned review's reviewer from this node ([#762](https://github.com/cosmicspork/tracon/issues/762)) ([07a08bb](https://github.com/cosmicspork/tracon/commit/07a08bbb2b481bf42935bd1a790ff1d97b568328))


### Bug Fixes

* **environments:** warm the base cache when an entry's prepare_credentials change ([#760](https://github.com/cosmicspork/tracon/issues/760)) ([a59ec92](https://github.com/cosmicspork/tracon/commit/a59ec9299207bc8ceaa64211e31b53100578f57c))
* **jira:** say the Jira writes are asked, and that issue_create's key comes later ([#741](https://github.com/cosmicspork/tracon/issues/741)) ([c0fcd91](https://github.com/cosmicspork/tracon/commit/c0fcd916b81e676336f0245232ed28117567c932))
* **mesh:** mirror the owner's reviewer and verdict on a peer's review ([#761](https://github.com/cosmicspork/tracon/issues/761)) ([7451379](https://github.com/cosmicspork/tracon/commit/74513795e79491515fa89fe3ae06b3cbda1d65c5))
* **review:** accept an external resubmission from another worktree of the same branch ([#765](https://github.com/cosmicspork/tracon/issues/765)) ([fbe97d0](https://github.com/cosmicspork/tracon/commit/fbe97d0477501bed1edbd389a107594acc9b5cb5))
* **review:** send the AI reviewer's findings once in review_status ([#763](https://github.com/cosmicspork/tracon/issues/763)) ([788538c](https://github.com/cosmicspork/tracon/commit/788538cb01ae5500ac4808019e21b388b635217d))
* **session:** bring the answer to request_egress back to a session that ended its turn ([#757](https://github.com/cosmicspork/tracon/issues/757)) ([db1d23e](https://github.com/cosmicspork/tracon/commit/db1d23e1732e646efaf81b7012155d7519baee6d))
* **setup:** name a trial's refused hosts while it runs, and let it be cancelled ([#758](https://github.com/cosmicspork/tracon/issues/758)) ([122c988](https://github.com/cosmicspork/tracon/commit/122c98889ab42dfbecedaa0692c1504dd3b0fa0d))
* **setup:** say trials are never lent prepare_credentials, and that given fields replace the draft ([#759](https://github.com/cosmicspork/tracon/issues/759)) ([62e4a9e](https://github.com/cosmicspork/tracon/commit/62e4a9e73f33ba98f194514f427272afc4b38b7e))
* **spa:** fold stale shown work on a review to its header ([#753](https://github.com/cosmicspork/tracon/issues/753)) ([18334b8](https://github.com/cosmicspork/tracon/commit/18334b8c60b235c77c074d43ca5302d19d09e57f))
* **spa:** mobile fixes for errors, the composer, tasks, and reconnects ([#730](https://github.com/cosmicspork/tracon/issues/730)) ([5448932](https://github.com/cosmicspork/tracon/commit/544893232e6faff12b48836e0fdc858cc24f779a))
* **spa:** put the reviewer's verdict above shown work on a review ([#754](https://github.com/cosmicspork/tracon/issues/754)) ([0d1ba4f](https://github.com/cosmicspork/tracon/commit/0d1ba4fec68175a9621e260522d2cbf5a508f85d))

## [0.43.0](https://github.com/cosmicspork/tracon/compare/v0.42.0...v0.43.0) (2026-10-29)


### Features

* **mesh:** leave a channel, and send nothing on one without a key ([#728](https://github.com/cosmicspork/tracon/issues/728)) ([77dcfc4](https://github.com/cosmicspork/tracon/commit/77dcfc4ff9fcb4b259189744d48814c0db90b94f))
* **sessions:** start a new session from a chosen base branch ([#727](https://github.com/cosmicspork/tracon/issues/727)) ([46c28eb](https://github.com/cosmicspork/tracon/commit/46c28eb04483cb217cc05ef7c9914d50f2b273ee))


### Bug Fixes

* **mesh:** mark the hub down only when it is unreachable, and log it ([#729](https://github.com/cosmicspork/tracon/issues/729)) ([3cdbfab](https://github.com/cosmicspork/tracon/commit/3cdbfab38ff6f1a3b46db52f3626901ea30eb8f3))
* **repo-image:** allow LD_LIBRARY_PATH in a repository's image ([#724](https://github.com/cosmicspork/tracon/issues/724)) ([c0ff169](https://github.com/cosmicspork/tracon/commit/c0ff169bd1eb803266bbe4aa197c86ad2f100c4b))
* **review:** count only added lines toward the submit_review line cap ([#721](https://github.com/cosmicspork/tracon/issues/721)) ([cf01c38](https://github.com/cosmicspork/tracon/commit/cf01c38daaabbd5db66af42c2fb07f36fdea19bd))
* **spa:** reflow the usage tables instead of scrolling them ([#722](https://github.com/cosmicspork/tracon/issues/722)) ([178c285](https://github.com/cosmicspork/tracon/commit/178c285eaf8de5c7a2ec32f6fe53487e02ac70bd))
* **spa:** start a work item's session in its project's repository ([#726](https://github.com/cosmicspork/tracon/issues/726)) ([669a2fc](https://github.com/cosmicspork/tracon/commit/669a2fca4c6e44b4ef4c8273f9cf3938160190e9))

## [0.42.0](https://github.com/cosmicspork/tracon/compare/v0.41.1...v0.42.0) (2026-10-29)


### ⚠ BREAKING CHANGES

* **work:** remove briefs, acceptance criteria and selected context ([#716](https://github.com/cosmicspork/tracon/issues/716))

### Features

* **egress:** ask the operator when a warm-up is refused a host ([#711](https://github.com/cosmicspork/tracon/issues/711)) ([72e0c3a](https://github.com/cosmicspork/tracon/commit/72e0c3a7ac2d360be576a670b76df1f79e13da59))
* **spa:** replace the rail footer with node and hub status lights ([#717](https://github.com/cosmicspork/tracon/issues/717)) ([1cbee23](https://github.com/cosmicspork/tracon/commit/1cbee233d0dbd18241dc9bc33a6435d7abd317b9))


### Bug Fixes

* **outcome:** name the request a session's work was published as ([#719](https://github.com/cosmicspork/tracon/issues/719)) ([561d431](https://github.com/cosmicspork/tracon/commit/561d431f7d6aa529bed0596d6ba607c7aac4250f))
* **session:** start a reviewer on a task its submitter still holds ([#718](https://github.com/cosmicspork/tracon/issues/718)) ([f1d8735](https://github.com/cosmicspork/tracon/commit/f1d87354a20ccdf5a55978bbb313bc3739faf676))
* **spa:** head a plan session's outcome with the plan it wrote ([#712](https://github.com/cosmicspork/tracon/issues/712)) ([b9cccb3](https://github.com/cosmicspork/tracon/commit/b9cccb3ea409d699af7234d387bbf9687446b651))
* **spa:** head a review session's outcome with the verdict it gave ([#715](https://github.com/cosmicspork/tracon/issues/715)) ([ff8a62b](https://github.com/cosmicspork/tracon/commit/ff8a62bc39d0f954010eefa7bcae213a027a9875))
* **spa:** offer closing the task on a live session whose request merged ([#720](https://github.com/cosmicspork/tracon/issues/720)) ([3ca9935](https://github.com/cosmicspork/tracon/commit/3ca99351eb0357b5f1d38a550fbf97fa2d80eff5))


### Code Refactoring

* **work:** remove briefs, acceptance criteria and selected context ([#716](https://github.com/cosmicspork/tracon/issues/716)) ([358e12c](https://github.com/cosmicspork/tracon/commit/358e12c9670a411d603b8f8426f096381040cc51))

## [0.41.1](https://github.com/cosmicspork/tracon/compare/v0.41.0...v0.41.1) (2026-10-28)


### Bug Fixes

* **mesh:** keep a peer's review as its owner last listed it ([#709](https://github.com/cosmicspork/tracon/issues/709)) ([4d1f9c6](https://github.com/cosmicspork/tracon/commit/4d1f9c60c919ea80dd5927b8e1bcddc155788e5b))

## [0.41.0](https://github.com/cosmicspork/tracon/compare/v0.40.1...v0.41.0) (2026-10-27)


### Features

* **session:** ask an old session in its own conversation, and compact it ([#695](https://github.com/cosmicspork/tracon/issues/695)) ([c9343b2](https://github.com/cosmicspork/tracon/commit/c9343b2a5b697817f24d6b253a6934e577b64a8a))
* **spa:** cut narrative copy to labels and put explanation behind a help icon ([#707](https://github.com/cosmicspork/tracon/issues/707)) ([cf67c76](https://github.com/cosmicspork/tracon/commit/cf67c76b2cfddd4b5bd4c568a81d5f2daed0e730))


### Bug Fixes

* **repos:** clone a repository named by its identity before building it ([#697](https://github.com/cosmicspork/tracon/issues/697)) ([bf960fa](https://github.com/cosmicspork/tracon/commit/bf960fa052ab4b9524d1c566bfdabaa378dad196))
* say counts, states and sources in words ([#704](https://github.com/cosmicspork/tracon/issues/704)) ([2f80905](https://github.com/cosmicspork/tracon/commit/2f809059012e8375c59287e8f1b5b92f75af47ad))
* **spa:** draw errors as errors ([#702](https://github.com/cosmicspork/tracon/issues/702)) ([ba321fc](https://github.com/cosmicspork/tracon/commit/ba321fcdfedffe831df93659c907cb8faaa4a330))
* **spa:** keep links inside a sentence inline on phones ([#700](https://github.com/cosmicspork/tracon/issues/700)) ([4be6e7d](https://github.com/cosmicspork/tracon/commit/4be6e7d0c77825ecb023671f1def311410e6b978))
* **spa:** let the rail footer say what is wrong in full ([#701](https://github.com/cosmicspork/tracon/issues/701)) ([b6770e4](https://github.com/cosmicspork/tracon/commit/b6770e43e86cf485207e8bdb7215bba723502ad5))
* **spa:** render the markup that messages and documents carry ([#705](https://github.com/cosmicspork/tracon/issues/705)) ([76e1829](https://github.com/cosmicspork/tracon/commit/76e1829c7e5cbef937bdfc0cd94e88ecd1d19b49))
* **spa:** stop screens contradicting themselves ([#706](https://github.com/cosmicspork/tracon/issues/706)) ([e300f47](https://github.com/cosmicspork/tracon/commit/e300f47d52d77a2072a987642f46f0bde35bc957))
* **spa:** wrap what was cut or pushed off-screen ([#703](https://github.com/cosmicspork/tracon/issues/703)) ([b516dad](https://github.com/cosmicspork/tracon/commit/b516dad9c992b619a99e0ca0edf630a305d1aa39))

## [0.40.1](https://github.com/cosmicspork/tracon/compare/v0.40.0...v0.40.1) (2026-10-26)


### Bug Fixes

* **continuation:** surface every round of requested changes ([#693](https://github.com/cosmicspork/tracon/issues/693)) ([a993e12](https://github.com/cosmicspork/tracon/commit/a993e12b67e5ddd1d0e7c37027279bd8f5bfbe4a))
* **mesh:** restore peer reviews wrongly marked gone ([#690](https://github.com/cosmicspork/tracon/issues/690)) ([71d5d2d](https://github.com/cosmicspork/tracon/commit/71d5d2df1bcbc58531e370a1134b4fd0a9db927c))
* **mesh:** show a peer's failed publication on the hub ([#689](https://github.com/cosmicspork/tracon/issues/689)) ([46335c7](https://github.com/cosmicspork/tracon/commit/46335c7cccec4f5c459c454226fb54335b92fcc5))
* **review:** finish a publication whose approving request went away ([#691](https://github.com/cosmicspork/tracon/issues/691)) ([cc1a008](https://github.com/cosmicspork/tracon/commit/cc1a00825de29bb0cde56172b589e2685a782312))
* **session:** close and continue a suspended session exactly once ([#692](https://github.com/cosmicspork/tracon/issues/692)) ([b7aff96](https://github.com/cosmicspork/tracon/commit/b7aff96695fe6889a13710244dae947653d47e05))
* **spa:** clicking a file the editor can't take still shows it ([#688](https://github.com/cosmicspork/tracon/issues/688)) ([0d9d89d](https://github.com/cosmicspork/tracon/commit/0d9d89d7b77829701b568268b75749cd55ccf94e))
* **spa:** link a session's page to what it may do ([#687](https://github.com/cosmicspork/tracon/issues/687)) ([eae4535](https://github.com/cosmicspork/tracon/commit/eae45350e9b5df0d5af74eeabf53a257eca3803e))

## [0.40.0](https://github.com/cosmicspork/tracon/compare/v0.39.0...v0.40.0) (2026-10-26)


### Features

* **approvals:** diff doc_write approvals against the current document ([#658](https://github.com/cosmicspork/tracon/issues/658)) ([a28195b](https://github.com/cosmicspork/tracon/commit/a28195b752a5ac9e4a9897d12fb8966e3852a1ab))
* **claude:** defer the node's tools behind Claude Code's tool search ([#675](https://github.com/cosmicspork/tracon/issues/675)) ([634a2cc](https://github.com/cosmicspork/tracon/commit/634a2cc535b81eeba6e2c56b4849421c5d0b1eb0))
* **docs:** let agents write and delete documents of either format ([#660](https://github.com/cosmicspork/tracon/issues/660)) ([552f246](https://github.com/cosmicspork/tracon/commit/552f246a4a248d64c1f16c41ef3c3c9f0ca6e2ba))
* **mcp:** let agents amend a memory's wording with the operator's approval ([#666](https://github.com/cosmicspork/tracon/issues/666)) ([c24da78](https://github.com/cosmicspork/tracon/commit/c24da78bebe15aa01cc48ea5eb5862ab698b2554))
* **mcp:** let retain propose a correction that replaces an existing memory ([#659](https://github.com/cosmicspork/tracon/issues/659)) ([407abeb](https://github.com/cosmicspork/tracon/commit/407abeb0e6d00b66d757ae2b6be1b214389e3aad))
* **review:** take an operator note on submit_review, shown with shown work ([#681](https://github.com/cosmicspork/tracon/issues/681)) ([927cd90](https://github.com/cosmicspork/tracon/commit/927cd901b414f6e7fdcf9a27a49d13f8fa74375f))
* **spa:** one-line checks, clickable files and the PR link on the review page ([#679](https://github.com/cosmicspork/tracon/issues/679)) ([fe512c7](https://github.com/cosmicspork/tracon/commit/fe512c76027330c83b246dbbfc5eec4abba9f0de))
* **spa:** put a work's links at the top of its page and drop the internals ([#680](https://github.com/cosmicspork/tracon/issues/680)) ([6f8bc15](https://github.com/cosmicspork/tracon/commit/6f8bc15eb52fe08c95ede57416735084286058cf))


### Bug Fixes

* **memory:** tell sessions only their own project's facts ([#674](https://github.com/cosmicspork/tracon/issues/674)) ([150a850](https://github.com/cosmicspork/tracon/commit/150a850064245e1e37660573d0e31f37c20400e2))
* **mesh:** keep a peer's review, checks and branch as its owner has them ([#684](https://github.com/cosmicspork/tracon/issues/684)) ([0781319](https://github.com/cosmicspork/tracon/commit/0781319ccaa94047e45cf396ccdde59e71ac9a85))
* **review:** refuse to publish into a base the forge no longer has ([#683](https://github.com/cosmicspork/tracon/issues/683)) ([e83b9ca](https://github.com/cosmicspork/tracon/commit/e83b9cac77936ec4a43be7623498a2c802d90b42))
* **spa:** grow edit textareas to their content, up to the visible page ([#656](https://github.com/cosmicspork/tracon/issues/656)) ([2df8b99](https://github.com/cosmicspork/tracon/commit/2df8b999c046ad2f52d05c54d83c870db4c13508))
* **spa:** say task and session instead of work item and attempt ([#682](https://github.com/cosmicspork/tracon/issues/682)) ([2657600](https://github.com/cosmicspork/tracon/commit/2657600ab194b828c14714ecfdc659a2eed2281e))
* **work:** only the operator closes a task; keep it open through CI and review ([#685](https://github.com/cosmicspork/tracon/issues/685)) ([fb1b2b8](https://github.com/cosmicspork/tracon/commit/fb1b2b824342f97cbea31c8569a0a5ee99a08e56))
* **wrapper:** keep the tray reading the queue while a session-less approval waits ([#657](https://github.com/cosmicspork/tracon/issues/657)) ([ff9d093](https://github.com/cosmicspork/tracon/commit/ff9d0931ee246d9d45830b38938f7e9bd116a309))

## [0.39.0](https://github.com/cosmicspork/tracon/compare/v0.38.0...v0.39.0) (2026-10-25)


### Features

* **tasks:** project tabs, search and an editor for tasks ([#652](https://github.com/cosmicspork/tracon/issues/652)) ([881ba51](https://github.com/cosmicspork/tracon/commit/881ba5124d84fd02ae5815c6f46c1aeefbeb9247))
* **work:** edit, search and named priorities for tasks, with full ledger tools for agents ([#651](https://github.com/cosmicspork/tracon/issues/651)) ([932481f](https://github.com/cosmicspork/tracon/commit/932481fe41e9165b5b32f1af423def62653f0fb0))


### Bug Fixes

* **tasks:** hide empty project tabs and offer only real projects ([#653](https://github.com/cosmicspork/tracon/issues/653)) ([9455e08](https://github.com/cosmicspork/tracon/commit/9455e0899bd257cdef7d32b8e37e209c42e520d4))
* **wrapper:** give the Linux app icon a rounded, inset tile ([#646](https://github.com/cosmicspork/tracon/issues/646)) ([5980445](https://github.com/cosmicspork/tracon/commit/59804451e7b442865e62bdfe283532fcd9c54cd3))

## [0.38.0](https://github.com/cosmicspork/tracon/compare/v0.37.0...v0.38.0) (2026-10-24)


### Features

* **providers:** hold a sign-in per channel ([#641](https://github.com/cosmicspork/tracon/issues/641)) ([58092ba](https://github.com/cosmicspork/tracon/commit/58092ba06258d29d79b03805cd3b499cc77cac42))


### Bug Fixes

* **devcontainer:** mount any checkout at the fixed workspace path ([#643](https://github.com/cosmicspork/tracon/issues/643)) ([1e52f2c](https://github.com/cosmicspork/tracon/commit/1e52f2c3386b66e6e313b6aac15a353d134c44e3))
* **release:** rebuild version-bumped files from main ([#645](https://github.com/cosmicspork/tracon/issues/645)) ([d8d0397](https://github.com/cosmicspork/tracon/commit/d8d0397d23791dadfe87783783adb2b20c509c68))
* **wrapper:** show a white tray glyph on a dark Linux desktop ([#644](https://github.com/cosmicspork/tracon/issues/644)) ([8692598](https://github.com/cosmicspork/tracon/commit/8692598fe0c54487b47689480b372e829288cf2b))

## [0.37.0](https://github.com/cosmicspork/tracon/compare/v0.36.0...v0.37.0) (2026-10-23)


### Features

* **providers:** name the channels a sign-in replaces and ask first ([#636](https://github.com/cosmicspork/tracon/issues/636)) ([f7c20e7](https://github.com/cosmicspork/tracon/commit/f7c20e732339cfe3c211b545bb030a01f923c415))


### Bug Fixes

* **review:** submit the first commit of an empty repository ([#635](https://github.com/cosmicspork/tracon/issues/635)) ([67e7cb9](https://github.com/cosmicspork/tracon/commit/67e7cb965cea69b6022498507872a70bc0b5b601))

## [0.36.0](https://github.com/cosmicspork/tracon/compare/v0.35.0...v0.36.0) (2026-10-23)


### ⚠ BREAKING CHANGES

* **harness:** remove the OpenCode harness; tracon-agent runs every non-Claude model ([#633](https://github.com/cosmicspork/tracon/issues/633))

### Features

* **harness:** remove the OpenCode harness; tracon-agent runs every non-Claude model ([#633](https://github.com/cosmicspork/tracon/issues/633)) ([0daf631](https://github.com/cosmicspork/tracon/commit/0daf6319537df9cae127e0e5c501213885836a67))
* **review:** auto/manual reviewer trigger, clearer reviewer states, and the AI's changes in one click ([#627](https://github.com/cosmicspork/tracon/issues/627)) ([3db3aab](https://github.com/cosmicspork/tracon/commit/3db3aabdb7e80adf17566fad85192e3a0f60f9f8))
* **review:** give reviewers evidence and say what verdicts rest on ([#628](https://github.com/cosmicspork/tracon/issues/628)) ([de14cef](https://github.com/cosmicspork/tracon/commit/de14cefd30585652a69d0befa2e2c9b08be29fb8))

## [0.35.0](https://github.com/cosmicspork/tracon/compare/v0.34.0...v0.35.0) (2026-10-22)


### Features

* **adapter:** run tracon-agent under the node as the experimental native harness ([#604](https://github.com/cosmicspork/tracon/issues/604)) ([b356187](https://github.com/cosmicspork/tracon/commit/b356187138a12857e1255e6e82b31306b0709ffe))
* **agent:** add tracon-agent, a standalone native harness spike ([#602](https://github.com/cosmicspork/tracon/issues/602)) ([68382d9](https://github.com/cosmicspork/tracon/commit/68382d952951e0e4860a9c34964e4b2804273a52))
* **agent:** compact a native session's context before it outgrows the model's window ([#620](https://github.com/cosmicspork/tracon/issues/620)) ([12cc701](https://github.com/cosmicspork/tracon/commit/12cc7013feadb89e89f181ca5a1a1783e6e0069d))
* **agent:** journal sessions so a new process can load them, and retry and guard model requests ([#611](https://github.com/cosmicspork/tracon/issues/611)) ([a24fc71](https://github.com/cosmicspork/tracon/commit/a24fc71da6accc2505000e094dcef0892468d2ee))
* **agent:** run native sessions on the Codex subscription over the Responses API ([#621](https://github.com/cosmicspork/tracon/issues/621)) ([10c889c](https://github.com/cosmicspork/tracon/commit/10c889c929b465fae1e6b81a9bf632532b458b41))
* **agent:** serve the node over ACP with a permission gate and node tools ([#603](https://github.com/cosmicspork/tracon/issues/603)) ([ff8cfe9](https://github.com/cosmicspork/tracon/commit/ff8cfe94786e4e65ebe937251a823428321bad44))
* **credentials:** revoke a removed credential across the mesh and refuse its hand-back ([#608](https://github.com/cosmicspork/tracon/issues/608)) ([7186808](https://github.com/cosmicspork/tracon/commit/71868086fd68d4716136e7822f353104aa30d651))
* **gateway:** record Codex subscription limit snapshots per call and show them ([#616](https://github.com/cosmicspork/tracon/issues/616)) ([bd313e7](https://github.com/cosmicspork/tracon/commit/bd313e7d224d07b695db631fec2db733b7859b22))
* **mcp:** add github_issue_comment, an approval-gated GitHub issue comment tool ([#595](https://github.com/cosmicspork/tracon/issues/595)) ([993a34a](https://github.com/cosmicspork/tracon/commit/993a34a98f43b7d25dd25afcc492a1da8a034496))
* **mcp:** add pr_ready and mr_ready, approval-gated draft toggles ([#617](https://github.com/cosmicspork/tracon/issues/617)) ([0614d18](https://github.com/cosmicspork/tracon/commit/0614d182f39ed525626666c97d22b6af7166da27))
* **mesh:** send a peer the forge identity and let it clone the repository itself ([#591](https://github.com/cosmicspork/tracon/issues/591)) ([a1b8598](https://github.com/cosmicspork/tracon/commit/a1b8598848f638dec0e9a1ed760b959fc8689356))
* **mesh:** show and decide a peer's session-less approval cards ([#605](https://github.com/cosmicspork/tracon/issues/605)) ([dfd7cc7](https://github.com/cosmicspork/tracon/commit/dfd7cc754b750ed136ffbb5a759a906894e8cf63))
* **native:** per-model settings, live command output, superseded-read elision and strict tools ([#622](https://github.com/cosmicspork/tracon/issues/622)) ([43bf6d8](https://github.com/cosmicspork/tracon/commit/43bf6d884b9368d2a51a7fec589e33cf51700964))
* **native:** subagents that run together and return shaped results ([#624](https://github.com/cosmicspork/tracon/issues/624)) ([3090c7b](https://github.com/cosmicspork/tracon/commit/3090c7b5d64a5e35e136e4a119f1f5ea8dd159c2))
* **session:** hold a session at its budget and let the operator raise it ([#609](https://github.com/cosmicspork/tracon/issues/609)) ([1aa385a](https://github.com/cosmicspork/tracon/commit/1aa385a2182fc2a1d6a6146964db38098217e665))
* **session:** name a session's repository by its forge identity and retire host checkouts ([#588](https://github.com/cosmicspork/tracon/issues/588)) ([25cc9ed](https://github.com/cosmicspork/tracon/commit/25cc9ede0d933e24359d737e4ff57e312e6f8832))
* **session:** restart a native harness that dies and carry its session on, and match usage by request ([#619](https://github.com/cosmicspork/tracon/issues/619)) ([98d0b67](https://github.com/cosmicspork/tracon/commit/98d0b6732e708b5dcd31da32aefb21db02fb97ac))
* **usage:** break usage down by provider, model, day and session, with CSV export ([#615](https://github.com/cosmicspork/tracon/issues/615)) ([e2d2375](https://github.com/cosmicspork/tracon/commit/e2d2375c378d8b8bc5652c97ff263cb00ec65956))


### Bug Fixes

* **mesh:** close a peer's mirrored approval cards when it leaves the channel ([#618](https://github.com/cosmicspork/tracon/issues/618)) ([6af17ed](https://github.com/cosmicspork/tracon/commit/6af17ed702adedaabac6bcc76b709b5e7227c26d))
* **policy:** deliver policy rollouts to peers that were offline at push time ([#596](https://github.com/cosmicspork/tracon/issues/596)) ([c125251](https://github.com/cosmicspork/tracon/commit/c1252514f4849863a05bec383a7fd8e64fc50f16))
* **review:** give uv a temporary cache in required checks ([#613](https://github.com/cosmicspork/tracon/issues/613)) ([8924611](https://github.com/cosmicspork/tracon/commit/8924611cd510e40ac3d1179d596523a11f0d9efe))
* **review:** say a reused failed check returns again unless rerun ([#614](https://github.com/cosmicspork/tracon/issues/614)) ([d5c9ce3](https://github.com/cosmicspork/tracon/commit/d5c9ce3070c506bc998ce4a46cb8e61e330e58c8))
* **review:** squash with the agent's own message, never the PR description ([#597](https://github.com/cosmicspork/tracon/issues/597)) ([a8d2719](https://github.com/cosmicspork/tracon/commit/a8d271999a956f6ce7f4c57cd2af8a2356b035ce))
* **spa:** soft-wrap the review screen's commit message boxes ([#612](https://github.com/cosmicspork/tracon/issues/612)) ([4ea06d8](https://github.com/cosmicspork/tracon/commit/4ea06d827831f5bd647a6e1321aebd3b061f1e38))
* **workspace:** stage a workspace export under /tmp ([#589](https://github.com/cosmicspork/tracon/issues/589)) ([9f469a1](https://github.com/cosmicspork/tracon/commit/9f469a114b2c96d26867e769140987e602fe23eb))

## [0.34.0](https://github.com/cosmicspork/tracon/compare/v0.33.3...v0.34.0) (2026-10-18)


### Features

* **broker:** let a credential's repos name a forge group with `/**` ([#574](https://github.com/cosmicspork/tracon/issues/574)) ([ca5b196](https://github.com/cosmicspork/tracon/commit/ca5b1965a3d67aa4bd82844461da9dba854bdfff))
* **cli:** add repo set --prepare-credential and report a stale save plainly ([#572](https://github.com/cosmicspork/tracon/issues/572)) ([e348790](https://github.com/cosmicspork/tracon/commit/e34879014a2216d053ecf97ebeb18b3090d50ec2))
* **docs:** operator-configured document kinds in node.toml ([#581](https://github.com/cosmicspork/tracon/issues/581)) ([9a1269e](https://github.com/cosmicspork/tracon/commit/9a1269e959cc8ab406b6299a0dbd0ce459ce38ec))
* **mcp:** let an external harness bind work_discover items to a project ([#576](https://github.com/cosmicspork/tracon/issues/576)) ([c96ea4d](https://github.com/cosmicspork/tracon/commit/c96ea4dbf53312e4b97d564b787faa11a19b54d9))
* **mesh:** show and answer a peer's operator questions ([#584](https://github.com/cosmicspork/tracon/issues/584)) ([13a7733](https://github.com/cosmicspork/tracon/commit/13a77331c155d2158da21b5fe2be14230ac6e622))
* **node:** scope tracon tools to the session's phase and trim wait wording ([#578](https://github.com/cosmicspork/tracon/issues/578)) ([7cef0d7](https://github.com/cosmicspork/tracon/commit/7cef0d7c5550d2e10c7fe731dcc0d4e7b675c9f1))
* **review:** let review sessions exercise the candidate and record per-criterion findings ([#583](https://github.com/cosmicspork/tracon/issues/583)) ([aace3b8](https://github.com/cosmicspork/tracon/commit/aace3b8fabbaa7a5f447e9e544938ae58d68acbc))
* **review:** reconcile a publication finished by hand ([#580](https://github.com/cosmicspork/tracon/issues/580)) ([91d13e4](https://github.com/cosmicspork/tracon/commit/91d13e47235d086a8968f66826af08e93cf97762))
* **review:** start review sessions from the candidate, and by hand ([#582](https://github.com/cosmicspork/tracon/issues/582)) ([11c85e9](https://github.com/cosmicspork/tracon/commit/11c85e9fee401fa31c772eafbe56100b1b523026))
* **spa:** bind a channel's review model in Settings ([#577](https://github.com/cosmicspork/tracon/issues/577)) ([3dcec0b](https://github.com/cosmicspork/tracon/commit/3dcec0b49b662bee806664c0c19c3279f3c2b942))


### Bug Fixes

* **cli:** remove credentials through the running node ([#564](https://github.com/cosmicspork/tracon/issues/564)) ([23351ee](https://github.com/cosmicspork/tracon/commit/23351eedc413a4a988b0d6f8b1f26444f8fa6d2d))
* **podman:** record the requested image's digest name, not RepoDigests[0] ([#573](https://github.com/cosmicspork/tracon/issues/573)) ([06d22ee](https://github.com/cosmicspork/tracon/commit/06d22eed5fd063b3525a8d530bdf29d9680a44e1))
* **policy:** allow pipeline_list_by_sha with the other brokered reads ([#567](https://github.com/cosmicspork/tracon/issues/567)) ([936db23](https://github.com/cosmicspork/tracon/commit/936db2304da7a59b8d3e1c974ad40845f786ea36))
* **publish:** ship the agent's signed commit when it is the squash, and say which commit ships ([#566](https://github.com/cosmicspork/tracon/issues/566)) ([dbe2186](https://github.com/cosmicspork/tracon/commit/dbe2186d41c3cb425451eb630ff00d2c4df5d965))
* **review:** judge authorship only on commits a change update adds ([#565](https://github.com/cosmicspork/tracon/issues/565)) ([217ff5b](https://github.com/cosmicspork/tracon/commit/217ff5ba89e3929df4a7bfc4ee774235f7e6ea0a))
* **session:** hand a review sent back for changes to the session continuing its attempt ([#575](https://github.com/cosmicspork/tracon/issues/575)) ([43e8b23](https://github.com/cosmicspork/tracon/commit/43e8b2325135816a8c7ef7c1e05eb4ce78536b14))
* **session:** start managed-clone sessions from the fetched default branch ([#563](https://github.com/cosmicspork/tracon/issues/563)) ([4f67fdb](https://github.com/cosmicspork/tracon/commit/4f67fdb3c918a0693c7e11701b70ff804cd1275c))
* **spa:** import credentials from the Credentials card, not Forge tokens ([#562](https://github.com/cosmicspork/tracon/issues/562)) ([5fe4876](https://github.com/cosmicspork/tracon/commit/5fe4876e1cdc18e0104e85b4d37b6e3171c311f3))
* **spa:** render a work item's requirements as Markdown ([#561](https://github.com/cosmicspork/tracon/issues/561)) ([131f1f5](https://github.com/cosmicspork/tracon/commit/131f1f5c32daacaa149bfd3b3e5ce0af47441d93))
* **test:** give main's orientation wait test the stale_base field ([#585](https://github.com/cosmicspork/tracon/issues/585)) ([69e45ea](https://github.com/cosmicspork/tracon/commit/69e45ea2fa5d7131920c52f1ee43ec21033bf85c))

## [0.33.3](https://github.com/cosmicspork/tracon/compare/v0.33.2...v0.33.3) (2026-10-16)


### Bug Fixes

* **claude:** offer a session only the built-in tools it uses ([#541](https://github.com/cosmicspork/tracon/issues/541)) ([3c443a0](https://github.com/cosmicspork/tracon/commit/3c443a09cc4adcf0d78b7d00f9ff4d04ddf10b65))
* **cli:** end quietly when stdout's reader goes away ([#537](https://github.com/cosmicspork/tracon/issues/537)) ([3a4edce](https://github.com/cosmicspork/tracon/commit/3a4edce2567f7b264eb396d9d7636aed99c27e60))
* **cli:** hand an imported credential to the node running here ([#539](https://github.com/cosmicspork/tracon/issues/539)) ([9548153](https://github.com/cosmicspork/tracon/commit/9548153e503c79bbc25794aca66244fc318f5b98))
* **cli:** name the version read when repo set and repo rm save ([#536](https://github.com/cosmicspork/tracon/issues/536)) ([03f728c](https://github.com/cosmicspork/tracon/commit/03f728c7a91b3f9b1a4df5491e6466eaed91d52e))
* **config:** name the peer's file when a peer edit is refused here ([#538](https://github.com/cosmicspork/tracon/issues/538)) ([eee32a5](https://github.com/cosmicspork/tracon/commit/eee32a50b05df7f831419b92bdf4656b235e146c))
* **mcp:** write review prose for the repository's reviewers ([#524](https://github.com/cosmicspork/tracon/issues/524)) ([f791fe8](https://github.com/cosmicspork/tracon/commit/f791fe86fa915af7f02ba4efab82171ce24fd3a8))
* **mesh:** refuse a forwarded session for a repository the peer does not have ([#544](https://github.com/cosmicspork/tracon/issues/544)) ([68b9522](https://github.com/cosmicspork/tracon/commit/68b9522d62aa359e23d7fcdc5afa09be8706c62a))
* **node:** carry gh in the node image and check the forge CLI before publishing ([#547](https://github.com/cosmicspork/tracon/issues/547)) ([1644ef3](https://github.com/cosmicspork/tracon/commit/1644ef329ebac1c3343b59c426d697cfe744fbb7))
* **node:** fetch a managed clone before building its image ([#545](https://github.com/cosmicspork/tracon/issues/545)) ([6e3b4f6](https://github.com/cosmicspork/tracon/commit/6e3b4f65c7f71a0a3d6feb25de94212ccf6785a7))
* **node:** remove a settled publication's working repository and bundle ([#546](https://github.com/cosmicspork/tracon/issues/546)) ([6630d36](https://github.com/cosmicspork/tracon/commit/6630d367ebf5468245b63b34e3a859c053d96b05))
* **node:** single-flight repository image builds and base-cache warm-ups ([#548](https://github.com/cosmicspork/tracon/issues/548)) ([327c846](https://github.com/cosmicspork/tracon/commit/327c8462ab55aadae6dd53fb86101fabeacdc496))
* **notify:** reach every node of the channel when notify_operator names none ([#543](https://github.com/cosmicspork/tracon/issues/543)) ([8cb1b2a](https://github.com/cosmicspork/tracon/commit/8cb1b2a15a7f4bc569402a057c0684b51a98ff6b))
* **orientation:** give the execute session's plan its own larger cap ([#540](https://github.com/cosmicspork/tracon/issues/540)) ([94b341d](https://github.com/cosmicspork/tracon/commit/94b341d2ff0bc0c7b0ec43f03dfe5ac7d68b9e08))
* **show:** say a gitignored path is ignored, not missing from the workspace ([#542](https://github.com/cosmicspork/tracon/issues/542)) ([88a8d33](https://github.com/cosmicspork/tracon/commit/88a8d333eced921cbea6e5a0432566c9c33b632e))
* **spa:** render issue drafts and review summaries as Markdown ([#534](https://github.com/cosmicspork/tracon/issues/534)) ([7034659](https://github.com/cosmicspork/tracon/commit/70346593c6002f104c9f49eb2e21b0ea5f9a7169))
* **spa:** show pending recipe offers on Home and link to them ([#535](https://github.com/cosmicspork/tracon/issues/535)) ([4272a4d](https://github.com/cosmicspork/tracon/commit/4272a4d27732447d1b891976e0fce70eab2caf5e))

## [0.33.2](https://github.com/cosmicspork/tracon/compare/v0.33.1...v0.33.2) (2026-10-15)


### Bug Fixes

* **kube:** size probe pods apart from checks and preparations ([#508](https://github.com/cosmicspork/tracon/issues/508)) ([727e891](https://github.com/cosmicspork/tracon/commit/727e8916de4f9961ff134cbb4c826e94947a258a))

## [0.33.1](https://github.com/cosmicspork/tracon/compare/v0.33.0...v0.33.1) (2026-10-15)


### Bug Fixes

* **build:** install perl and make for the node image's vendored OpenSSL ([#501](https://github.com/cosmicspork/tracon/issues/501)) ([0ae2345](https://github.com/cosmicspork/tracon/commit/0ae23455ef3e98ca8d58d5575d5d7d423f319ccc))
* **mcp:** run consulta from a node-owned directory ([#503](https://github.com/cosmicspork/tracon/issues/503)) ([11e4b71](https://github.com/cosmicspork/tracon/commit/11e4b71f439b1ab3d1445a30cc2979bfe7c468cc))
* **service:** hand in-node launchd actions to a detached helper ([#504](https://github.com/cosmicspork/tracon/issues/504)) ([70dc414](https://github.com/cosmicspork/tracon/commit/70dc414f5477462940e19cfab0f06d812ab3c734))

## [0.33.0](https://github.com/cosmicspork/tracon/compare/v0.32.0...v0.33.0) (2026-10-14)


### Features

* **api:** edit every node.toml key remotely ([#496](https://github.com/cosmicspork/tracon/issues/496)) ([90b028a](https://github.com/cosmicspork/tracon/commit/90b028ac9bb285c460b490670d57c6372db3a264))
* **auth:** approve a sign-in or admin action from another browser ([#493](https://github.com/cosmicspork/tracon/issues/493)) ([ef1414b](https://github.com/cosmicspork/tracon/commit/ef1414bcd1427ef7d582c5138cf8b5dc3ff1e675))
* **auth:** enroll passkeys at pairing and confirm admin actions with one ([#488](https://github.com/cosmicspork/tracon/issues/488)) ([684f41b](https://github.com/cosmicspork/tracon/commit/684f41b142a7f5ec9ea6fcebbda6b1d841c9875e))
* **config:** refuse executable and file paths an agent could write ([#494](https://github.com/cosmicspork/tracon/issues/494)) ([b239d40](https://github.com/cosmicspork/tracon/commit/b239d402ad0c9bf294ba4eea67b034a580ca50dd))
* **kube:** build repository images with BuildKit and push them to a registry ([#485](https://github.com/cosmicspork/tracon/issues/485)) ([587a963](https://github.com/cosmicspork/tracon/commit/587a96356bb63f21597aa17fdfee1342bc882ecf))
* **kube:** carry lent credentials in a per-run Secret ([#481](https://github.com/cosmicspork/tracon/issues/481)) ([16a32a6](https://github.com/cosmicspork/tracon/commit/16a32a6e1e71a590ec49320157b9b91c73c11e77))
* **kube:** per-client egress grants for harness pods ([#486](https://github.com/cosmicspork/tracon/issues/486)) ([1a7d6fc](https://github.com/cosmicspork/tracon/commit/1a7d6fcb4f2be066b0d88042c7ddc3314a68a0d6))
* **kube:** size harness pods, name pull secrets, and give browsers shared memory ([#482](https://github.com/cosmicspork/tracon/issues/482)) ([683d3f5](https://github.com/cosmicspork/tracon/commit/683d3f5dd0dd066ed846fd031ebe1758869bc260))
* **mesh:** offer repository recipes to peers for confirmation ([#491](https://github.com/cosmicspork/tracon/issues/491)) ([af7a25e](https://github.com/cosmicspork/tracon/commit/af7a25e1c8eb2ea7a716f7f08d5f646b59566ece))
* **mesh:** read and patch a peer's configuration from an admin node ([#498](https://github.com/cosmicspork/tracon/issues/498)) ([083721e](https://github.com/cosmicspork/tracon/commit/083721ef07edc2a28190ec5f680f228c0a3958a9))
* **node:** reload what can be reloaded and restart safely, including on Kubernetes ([#495](https://github.com/cosmicspork/tracon/issues/495)) ([562b99d](https://github.com/cosmicspork/tracon/commit/562b99d803f3bb514ec98b55e88a3c8a23feaee6))
* **session:** layer OpenCode onto repository images ([#490](https://github.com/cosmicspork/tracon/issues/490)) ([32b8cd9](https://github.com/cosmicspork/tracon/commit/32b8cd9f0ebfc69d9c75387596b26d9e79735199))
* **session:** run Kubernetes sessions in the repository's image ([#489](https://github.com/cosmicspork/tracon/issues/489)) ([6e9a3b5](https://github.com/cosmicspork/tracon/commit/6e9a3b562406cfd6ae6c53b3975298cefe10a13a))
* **spa:** settings forms for every section, generated from the key schema ([#497](https://github.com/cosmicspork/tracon/issues/497)) ([a4ce87f](https://github.com/cosmicspork/tracon/commit/a4ce87f512bad879b3059cd6a0214ad80bdb5d1c))


### Bug Fixes

* **auth:** treat only a direct, loopback-addressed request as loopback ([#484](https://github.com/cosmicspork/tracon/issues/484)) ([023f376](https://github.com/cosmicspork/tracon/commit/023f3765f65a4301fddf804c43e34d05877ead62))
* **github:** serialise pr_merge per repository and retry a moved base ([#480](https://github.com/cosmicspork/tracon/issues/480)) ([ad206c3](https://github.com/cosmicspork/tracon/commit/ad206c320578fb311692ed070e9c66d0cc678508))
* **kube:** keep file modes and symlinks when moving workspaces ([#474](https://github.com/cosmicspork/tracon/issues/474)) ([2343d22](https://github.com/cosmicspork/tracon/commit/2343d222991a76fe2c4e3cd32c4f32a77f8d6d39))
* **kube:** report real exit codes, deadlines and image pins for captured runs ([#471](https://github.com/cosmicspork/tracon/issues/471)) ([949d4de](https://github.com/cosmicspork/tracon/commit/949d4de54671016cfcdc0a57ef5d9fc64f8c69f9))
* **mesh:** authorise the sender of every forwarded command and expire stale ones ([#473](https://github.com/cosmicspork/tracon/issues/473)) ([94e221c](https://github.com/cosmicspork/tracon/commit/94e221c7191944404849963ccd23ae83e24e56a5))
* **notify:** get pushes past Apple and say why when they are refused ([#472](https://github.com/cosmicspork/tracon/issues/472)) ([f25cc12](https://github.com/cosmicspork/tracon/commit/f25cc124b6cc5c53021d427d92ebebff0169b61f))
* **review:** keep a worktree branch that only looks like the node's placeholder ([#483](https://github.com/cosmicspork/tracon/issues/483)) ([bdf2358](https://github.com/cosmicspork/tracon/commit/bdf23587def42d4fa3db7dcaccc4e8d380ebcebf))
* **session:** keep a repository image from configuring the Claude harness ([#492](https://github.com/cosmicspork/tracon/issues/492)) ([85c3d66](https://github.com/cosmicspork/tracon/commit/85c3d66ddcc81dab70a86078722d8847eca45dbc))

## [0.32.0](https://github.com/cosmicspork/tracon/compare/v0.31.2...v0.32.0) (2026-10-13)


### Features

* lend registry credentials to the default branch's preparation ([#466](https://github.com/cosmicspork/tracon/issues/466)) ([4845bc1](https://github.com/cosmicspork/tracon/commit/4845bc1cce43ad9df25f6ed31a09de068a52939b))
* **mcp:** add run_dispatch and pipeline_retry, and enforce forge tool parity ([#467](https://github.com/cosmicspork/tracon/issues/467)) ([4a5bc7e](https://github.com/cosmicspork/tracon/commit/4a5bc7e3a4dc96d9b0462f3d8acbb120e7299d9c))
* **operator:** let an answer carry free text beside a choice ([#463](https://github.com/cosmicspork/tracon/issues/463)) ([5b0483f](https://github.com/cosmicspork/tracon/commit/5b0483f30c325f2e937da28e614e3f70655a9342))
* **session:** queue an operator's prompt sent while a turn runs ([#469](https://github.com/cosmicspork/tracon/issues/469)) ([18a8535](https://github.com/cosmicspork/tracon/commit/18a85356351896e7c25fbad3f00a12a9ec8d0434))


### Bug Fixes

* **checks:** report a failed preparation as itself, not as interrupted checks ([#465](https://github.com/cosmicspork/tracon/issues/465)) ([835e83e](https://github.com/cosmicspork/tracon/commit/835e83ef3d2428512f6279d71976b4bc403578f4))
* **embed:** drop vector neighbours below a similarity floor ([#464](https://github.com/cosmicspork/tracon/issues/464)) ([349e3d5](https://github.com/cosmicspork/tracon/commit/349e3d55c16b7eab7da43bc13c14b3a3c40eba79))
* **setup:** build a trial's Dockerfile instead of trying it in the harness image ([#468](https://github.com/cosmicspork/tracon/issues/468)) ([9f044a6](https://github.com/cosmicspork/tracon/commit/9f044a65b6d8b05cdb328f3fa56dfe9da91302f0))

## [0.31.2](https://github.com/cosmicspork/tracon/compare/v0.31.1...v0.31.2) (2026-10-12)


### Bug Fixes

* **session:** hold a session whose turn ends on an open wait, and bring the decision back as a prompt ([#453](https://github.com/cosmicspork/tracon/issues/453)) ([927c146](https://github.com/cosmicspork/tracon/commit/927c146ccae5f496a97ebc8c839418d97695d55e))

## [0.31.1](https://github.com/cosmicspork/tracon/compare/v0.31.0...v0.31.1) (2026-10-11)


### Bug Fixes

* guard a running node's sockets, find documents by title, retry dead model sends, and name a newer shipped policy ([#449](https://github.com/cosmicspork/tracon/issues/449)) ([24eaba5](https://github.com/cosmicspork/tracon/commit/24eaba501a7e8f19c4f77434a43d637e49060f0e))

## [0.31.0](https://github.com/cosmicspork/tracon/compare/v0.30.0...v0.31.0) (2026-10-11)


### Features

* follow GitHub reruns, ship the setup skill, edit commit messages under keep, and fix the 0.29.0 audit screens ([#436](https://github.com/cosmicspork/tracon/issues/436)) ([1ee1218](https://github.com/cosmicspork/tracon/commit/1ee1218d369f94bb01521c7c26eba32bef233ca0))
* **session:** prepare the workspace at launch and tell the session how it went ([#443](https://github.com/cosmicspork/tracon/issues/443)) ([ad4a4cb](https://github.com/cosmicspork/tracon/commit/ad4a4cbb77260731abafc180612839d831f3f634))
* **spa:** read the node's own tool calls as what they do in the transcript ([#445](https://github.com/cosmicspork/tracon/issues/445)) ([e2f00b2](https://github.com/cosmicspork/tracon/commit/e2f00b2c72de1b9ebd3c1d73c6c58d352e7757da))


### Bug Fixes

* **mcp:** offer session tools without a null required list ([#440](https://github.com/cosmicspork/tracon/issues/440)) ([2789df3](https://github.com/cosmicspork/tracon/commit/2789df38bc7122c3ece7c1ad05f0ca76dd9fe8d8))
* **session:** don't flag the node's documented wait polls as repetition ([#446](https://github.com/cosmicspork/tracon/issues/446)) ([821cc72](https://github.com/cosmicspork/tracon/commit/821cc72893fb136193cb37b157037953e8d38d76))
* **session:** tell a harness its call was refused by policy, and log why an upstream send failed ([#441](https://github.com/cosmicspork/tracon/issues/441)) ([7c3ea99](https://github.com/cosmicspork/tracon/commit/7c3ea9977b1e03f94e342c38251a1a71ae213c95))
* **spa:** keep a running tool run folded, strip harness error tags, and space operator card labels ([#439](https://github.com/cosmicspork/tracon/issues/439)) ([93deb28](https://github.com/cosmicspork/tracon/commit/93deb283447b242784f36862eba7370a13c4a39c))
* **spa:** read the worktree line for every workspace source ([#444](https://github.com/cosmicspork/tracon/issues/444)) ([e96a168](https://github.com/cosmicspork/tracon/commit/e96a1687633ff954165b146740544393fba4e5cc))
* tell a build of unreleased code from the release it follows ([#442](https://github.com/cosmicspork/tracon/issues/442)) ([6a9f5e2](https://github.com/cosmicspork/tracon/commit/6a9f5e2add4ccc4ffcf7023313aafcf7ee499d64))

## [0.30.0](https://github.com/cosmicspork/tracon/compare/v0.29.0...v0.30.0) (2026-10-09)


### Features

* **session:** name the session's forge repository and default the forge tools and submit_review to it ([#416](https://github.com/cosmicspork/tracon/issues/416)) ([134a98f](https://github.com/cosmicspork/tracon/commit/134a98fe33a7b4d4661c24609cf5bcd838f353cc))
* **spa:** render a session's messages as Markdown ([#415](https://github.com/cosmicspork/tracon/issues/415)) ([454c2cd](https://github.com/cosmicspork/tracon/commit/454c2cdf1b507e654935f63e3bf7601c915f108a))


### Bug Fixes

* **approvals:** title gated tools in words and give service_start a schema ([#427](https://github.com/cosmicspork/tracon/issues/427)) ([a8aab85](https://github.com/cosmicspork/tracon/commit/a8aab85820f87d87985919656527aef2ea22feb0))
* **boundary:** clone volumes without copying SELinux labels ([#412](https://github.com/cosmicspork/tracon/issues/412)) ([de5d815](https://github.com/cosmicspork/tracon/commit/de5d8155ca1b1b50e571d1a731dccfc835ee2a7d))
* **harness:** pin Claude Code 2.1.295 ([#434](https://github.com/cosmicspork/tracon/issues/434)) ([43952c2](https://github.com/cosmicspork/tracon/commit/43952c2879919421238f9109487b0935cb567895))
* **mcp:** return ask_operator within the wait budget and let question_status wait ([#425](https://github.com/cosmicspork/tracon/issues/425)) ([6db39e8](https://github.com/cosmicspork/tracon/commit/6db39e8f2944ed21083840d92bcbef1680cbb568))
* **mcp:** skip question_status in the asked-tool title guard ([#430](https://github.com/cosmicspork/tracon/issues/430)) ([52ba2a9](https://github.com/cosmicspork/tracon/commit/52ba2a9acf1afc84ee79f540eab74be220565224))
* **node:** read a process's start time from /proc on Linux ([#413](https://github.com/cosmicspork/tracon/issues/413)) ([33fcef2](https://github.com/cosmicspork/tracon/commit/33fcef2926a7a63b3c678baebddb15d8e6c4babb))
* **providers:** hide the unkeyed built-in API provider and take a declared one's key in place ([#432](https://github.com/cosmicspork/tracon/issues/432)) ([a32256a](https://github.com/cosmicspork/tracon/commit/a32256a8b0d4d6739d0135db6f9681488927ffbf))
* **review:** keep the base a squashed update merged as a second parent ([#429](https://github.com/cosmicspork/tracon/issues/429)) ([7983cd1](https://github.com/cosmicspork/tracon/commit/7983cd1737b1dfb4f0c23db35c0e2a05de359790))
* **review:** let a published review update the change it opened ([#428](https://github.com/cosmicspork/tracon/issues/428)) ([e09cd92](https://github.com/cosmicspork/tracon/commit/e09cd9253b5ee982d40a9fe60b0fc9a1c93b2088))
* **review:** run submit_review's checks on the node and let review_status wait ([#417](https://github.com/cosmicspork/tracon/issues/417)) ([12af162](https://github.com/cosmicspork/tracon/commit/12af1629eff25276203e49980f5b7a92a79d3e23))
* **review:** say what a failed check failed on, ahead of its tail ([#433](https://github.com/cosmicspork/tracon/issues/433)) ([ae2809d](https://github.com/cosmicspork/tracon/commit/ae2809da4e76765b0ead66490afb5da07ca361ad))
* **spa:** confirm memory deletes and trim home prose ([#408](https://github.com/cosmicspork/tracon/issues/408)) ([bf52a73](https://github.com/cosmicspork/tracon/commit/bf52a73a0b6ee69ca0388f25b59be36d97d05ff4))
* **spa:** give every session event kind a readable log line ([#420](https://github.com/cosmicspork/tracon/issues/420)) ([4fa235d](https://github.com/cosmicspork/tracon/commit/4fa235d39befa6532ae99da1c7263ab986250adc))
* **spa:** keep policy records from splitting a run of tool calls ([#411](https://github.com/cosmicspork/tracon/issues/411)) ([56f4169](https://github.com/cosmicspork/tracon/commit/56f416943f5bc6e050c6feb4fba8fe3a747171e7))
* **spa:** keep the permission card's title and answers on a phone ([#421](https://github.com/cosmicspork/tracon/issues/421)) ([072eaa0](https://github.com/cosmicspork/tracon/commit/072eaa0d9572f24932172dfe1c423cebc5db9d65))
* **spa:** keep the review verdict bar in view on a phone and show a decided review as decided ([#424](https://github.com/cosmicspork/tracon/issues/424)) ([953762f](https://github.com/cosmicspork/tracon/commit/953762fbb82afcea28694b2d217a0b99fb51521b))
* **spa:** list context documents and any kind the list does not name ([#419](https://github.com/cosmicspork/tracon/issues/419)) ([342282b](https://github.com/cosmicspork/tracon/commit/342282bec705dd4b7e9fb305812041f04621b566))
* **spa:** show declared models, keep repository commits and style, untick a failed push enrolment ([#423](https://github.com/cosmicspork/tracon/issues/423)) ([70efbe6](https://github.com/cosmicspork/tracon/commit/70efbe69b5b30ed7675cd9bceebf1ed368cb8bf0))
* **spa:** tell loading and failed lists apart from empty ones ([#426](https://github.com/cosmicspork/tracon/issues/426)) ([5733c95](https://github.com/cosmicspork/tracon/commit/5733c95b1d942600e2eca5c7223a8db51c88e58e))
* **work:** execute a written plan on Continue and offer only planning before one ([#422](https://github.com/cosmicspork/tracon/issues/422)) ([67a0989](https://github.com/cosmicspork/tracon/commit/67a0989f92d4f858a53b481c86d9e10b9221fa6b))

## [0.29.0](https://github.com/cosmicspork/tracon/compare/v0.28.0...v0.29.0) (2026-10-07)


### Features

* **boundary:** run the Podman gateway as its own user service, and start it when found stopped ([#377](https://github.com/cosmicspork/tracon/issues/377)) ([1d39a26](https://github.com/cosmicspork/tracon/commit/1d39a2682ef08c2d0926751213efee0bcad5c66c))
* draft, try and propose a repository's entry from a session ([#391](https://github.com/cosmicspork/tracon/issues/391)) ([b32a9e6](https://github.com/cosmicspork/tracon/commit/b32a9e6cba51bbf853f85ad4dac8d2f9bbfb79e9))
* follow a published request on its forge until it closes ([#393](https://github.com/cosmicspork/tracon/issues/393)) ([ab7d644](https://github.com/cosmicspork/tracon/commit/ab7d6444fccb7b27b763c46a52a40f13b9a25c56))
* give GitHub the CI tools GitLab has ([#399](https://github.com/cosmicspork/tracon/issues/399)) ([18b207a](https://github.com/cosmicspork/tracon/commit/18b207a11ae3eaae339d71125bd1112a62ef32c6))
* **jira:** list an issue's available transitions ([#401](https://github.com/cosmicspork/tracon/issues/401)) ([987dbee](https://github.com/cosmicspork/tracon/commit/987dbee4ace8ee3013e15e2bbc81f9309a4fff34))
* keep a review's unsent feedback and prose on the node ([#395](https://github.com/cosmicspork/tracon/issues/395)) ([7450eab](https://github.com/cosmicspork/tracon/commit/7450eab311ff47177ffe538cda503522d8c80949))
* keep a session's build output in a per-repository cache ([#390](https://github.com/cosmicspork/tracon/issues/390)) ([88fd338](https://github.com/cosmicspork/tracon/commit/88fd338bf887ea3ed8373ae7fd97325a1ea39adb))
* keep the verdict bar in reach and say why an action is unavailable ([#397](https://github.com/cosmicspork/tracon/issues/397)) ([8d265f8](https://github.com/cosmicspork/tracon/commit/8d265f8e848c6f916b6ce2f1ccf1f5ef00e16a78))
* **node:** keep the machine awake while a session works, and count only awake time against a card ([#379](https://github.com/cosmicspork/tracon/issues/379)) ([49fd41f](https://github.com/cosmicspork/tracon/commit/49fd41f7c479a5d7537de1e7b408d61da612dfd7))
* outcome record derived from recorded state ([#386](https://github.com/cosmicspork/tracon/issues/386)) ([003ca98](https://github.com/cosmicspork/tracon/commit/003ca986e8ff236bdfcf9706934bb96c6cb386ed))
* preview preparation and explain what a repository asks that the node will not do ([#388](https://github.com/cosmicspork/tracon/issues/388)) ([fba6477](https://github.com/cosmicspork/tracon/commit/fba647767f98f27c8c74bb0778e5a66cdc3f665c))
* publish as the operator's forge account, not as tracon ([#382](https://github.com/cosmicspork/tracon/issues/382)) ([c9cc82f](https://github.com/cosmicspork/tracon/commit/c9cc82f4946c4a87086158efdd047d8d717593ff))
* read a mirrored review's detail from the node that holds it ([#392](https://github.com/cosmicspork/tracon/issues/392)) ([0383ee5](https://github.com/cosmicspork/tracon/commit/0383ee527fb187804bdf6cb6d6d57d3c51736a5b))
* **review:** show publication readiness and recover a failed publish ([#381](https://github.com/cosmicspork/tracon/issues/381)) ([f61e53b](https://github.com/cosmicspork/tracon/commit/f61e53bf2be4c56a4eb0b73c663e5180ab1e9915))
* say what investigating, verifying and publishing would lack ([#387](https://github.com/cosmicspork/tracon/issues/387)) ([d45d666](https://github.com/cosmicspork/tracon/commit/d45d666e7ecc27532d36ca1923e7ca6c74e4ae07))
* service sidecars, started by name from a node catalogue ([#389](https://github.com/cosmicspork/tracon/issues/389)) ([7ce2ceb](https://github.com/cosmicspork/tracon/commit/7ce2ceb52c3e0844d4c3333b6c4f8fa6497c0ea2))
* **session:** a node restart ends a session as node_restart, and offers to continue it ([#375](https://github.com/cosmicspork/tracon/issues/375)) ([f46e8e7](https://github.com/cosmicspork/tracon/commit/f46e8e7122fd4890045ab2d74dee39ce61ed2307))
* **session:** choose what happens when a provider is exhausted ([#384](https://github.com/cosmicspork/tracon/issues/384)) ([bb8d36d](https://github.com/cosmicspork/tracon/commit/bb8d36dfb9229186d2636e667fdfda0a77207d7b))
* **session:** record a policy decision for every Claude Code tool call ([#383](https://github.com/cosmicspork/tracon/issues/383)) ([7fe0ea3](https://github.com/cosmicspork/tracon/commit/7fe0ea377d3c31e173592ef0f45a30376fd96557))
* **session:** record a publication on its session, and suspend a published session that goes idle ([#380](https://github.com/cosmicspork/tracon/issues/380)) ([4481a23](https://github.com/cosmicspork/tracon/commit/4481a23e57d9ae6b013ef4b3d7c2fb080568da26))
* **settings:** show what the node holds, kind by kind ([#402](https://github.com/cosmicspork/tracon/issues/402)) ([03a9b92](https://github.com/cosmicspork/tracon/commit/03a9b9270eb589c392bcdaf1df2b87ee85e5380d))
* ship one commit of the reviewed tree with the approved message and branch ([#394](https://github.com/cosmicspork/tracon/issues/394)) ([7b55a4d](https://github.com/cosmicspork/tracon/commit/7b55a4d29cf344d6f1e5175bc0a4289b721ed2ad))
* show what changed since the last verdict beside the full diff ([#396](https://github.com/cosmicspork/tracon/issues/396)) ([ad7a9c7](https://github.com/cosmicspork/tracon/commit/ad7a9c7f1bdc92f76e646f025aab02d643cb20d4))
* **work:** a continuation view for any piece of work, with continue, change approach and abandon ([#385](https://github.com/cosmicspork/tracon/issues/385)) ([8c2709c](https://github.com/cosmicspork/tracon/commit/8c2709ceebabc7a98851f8bb1060ee2976424269))


### Bug Fixes

* **desktop:** open external links with the host's launcher and the host's environment ([#378](https://github.com/cosmicspork/tracon/issues/378)) ([98605f9](https://github.com/cosmicspork/tracon/commit/98605f9d6f31d09a3f49e9f059409e67a2c1a436))
* **spa:** say where push enrollment failed ([#403](https://github.com/cosmicspork/tracon/issues/403)) ([6d4c208](https://github.com/cosmicspork/tracon/commit/6d4c20850ec2e200948501395a0bb7d91a6a1c67))

## [0.28.0](https://github.com/cosmicspork/tracon/compare/v0.27.0...v0.28.0) (2026-10-06)


### ⚠ BREAKING CHANGES

* **external:** answer external harnesses with no session ([#358](https://github.com/cosmicspork/tracon/issues/358))
* **store:** let reviews, approvals and questions name no session ([#357](https://github.com/cosmicspork/tracon/issues/357))

### Features

* **approvals:** reasons, changes_requested, schema-checked edits, approval API ([#361](https://github.com/cosmicspork/tracon/issues/361)) ([#367](https://github.com/cosmicspork/tracon/issues/367)) ([b6f46e7](https://github.com/cosmicspork/tracon/commit/b6f46e752f955b725dcb11ad37b14107f2dc3438))
* **egress:** ask the operator before a session's egress, rather than refusing it ([#372](https://github.com/cosmicspork/tracon/issues/372)) ([5eea44d](https://github.com/cosmicspork/tracon/commit/5eea44d1221219f8032224d8fe3a6814fe7c6a32))
* **external:** answer external harnesses with no session ([#358](https://github.com/cosmicspork/tracon/issues/358)) ([f3b0707](https://github.com/cosmicspork/tracon/commit/f3b07076cf569b477a519412cbf6d7d99790d2c3))
* **external:** show your own agents by lane on the home ([#359](https://github.com/cosmicspork/tracon/issues/359)) ([dae698d](https://github.com/cosmicspork/tracon/commit/dae698d63df4c3abd86aa0429642a212d8efd618))
* operator Jira search route for local clients ([#353](https://github.com/cosmicspork/tracon/issues/353)) ([070cc31](https://github.com/cosmicspork/tracon/commit/070cc31a7fbebd0a2cc4dc9b98d5502947087831))
* **review:** show_work, the agent's account of its work beside the diff ([#371](https://github.com/cosmicspork/tracon/issues/371)) ([9d3ad3a](https://github.com/cosmicspork/tracon/commit/9d3ad3a918f92a8a435a30d9fab05a55c7a6dac1))
* **session:** a work item's session starts working on its own ([#373](https://github.com/cosmicspork/tracon/issues/373)) ([05ffda7](https://github.com/cosmicspork/tracon/commit/05ffda74962f5823a09abe9bfdf5bfbe6e65bcaf))
* **spa:** full-page approval view for prose writes ([#361](https://github.com/cosmicspork/tracon/issues/361)) ([#370](https://github.com/cosmicspork/tracon/issues/370)) ([c4edb7e](https://github.com/cosmicspork/tracon/commit/c4edb7e8cc6baa051825e91b991205919eae4b48))
* **spa:** Jira wiki renderer, schema form model, and text diff ([#361](https://github.com/cosmicspork/tracon/issues/361)) ([#363](https://github.com/cosmicspork/tracon/issues/363)) ([affe722](https://github.com/cosmicspork/tracon/commit/affe722932db53e71c8d1537420d02f3e6b80782))
* **store:** let reviews, approvals and questions name no session ([#357](https://github.com/cosmicspork/tracon/issues/357)) ([8827c34](https://github.com/cosmicspork/tracon/commit/8827c34628f36957c679de169ebdf7a8a1cd84a7))
* track report_issue drafts with issue_report_status ([#362](https://github.com/cosmicspork/tracon/issues/362)) ([#366](https://github.com/cosmicspork/tracon/issues/366)) ([4c9679f](https://github.com/cosmicspork/tracon/commit/4c9679f71351cd74bc856a6304b92aa232dfb04c))


### Bug Fixes

* **policy:** drop no-production-deploy and keep prose out of deny matching ([#360](https://github.com/cosmicspork/tracon/issues/360)) ([#364](https://github.com/cosmicspork/tracon/issues/364)) ([2bdb2fd](https://github.com/cosmicspork/tracon/commit/2bdb2fd762343696d5bb34f68f0c9d7e25fbecf4))
* **review:** a same-commit retry that names another base retargets ([#356](https://github.com/cosmicspork/tracon/issues/356)) ([#369](https://github.com/cosmicspork/tracon/issues/369)) ([2ac5edd](https://github.com/cosmicspork/tracon/commit/2ac5eddb183b2f670e5dd553f0600cf1717ef351))
* **review:** let a resubmission retarget its base and rewrite an unopened branch ([#356](https://github.com/cosmicspork/tracon/issues/356)) ([#365](https://github.com/cosmicspork/tracon/issues/365)) ([185a5ab](https://github.com/cosmicspork/tracon/commit/185a5abee400198586eea717c30fae8f1b182712))
* **spa:** stop the review card styles leaking onto the decision bar ([#352](https://github.com/cosmicspork/tracon/issues/352)) ([cc995cf](https://github.com/cosmicspork/tracon/commit/cc995cf8e5f5dc914f63c7b60b3f38470af0b311))


### Performance Improvements

* **review:** bound submit_review latency for external harnesses ([#355](https://github.com/cosmicspork/tracon/issues/355)) ([#368](https://github.com/cosmicspork/tracon/issues/368)) ([5bfec2e](https://github.com/cosmicspork/tracon/commit/5bfec2e90f054dd7ae7b618ba9f0384de8506332))

## [0.27.0](https://github.com/cosmicspork/tracon/compare/v0.26.1...v0.27.0) (2026-10-05)


### Features

* **broker:** hold operator-decided calls as approvals instead of blocking ([#349](https://github.com/cosmicspork/tracon/issues/349)) ([d18bea0](https://github.com/cosmicspork/tracon/commit/d18bea0107a1e7aab7fb419bce704791f0c28bb6))
* **external:** label an external agent's calls with its lane ([#348](https://github.com/cosmicspork/tracon/issues/348)) ([427109a](https://github.com/cosmicspork/tracon/commit/427109a796e18fa8decf089b94cbe5adb705e62f))


### Bug Fixes

* **external:** answer the server/discover probe without attaching a session ([#347](https://github.com/cosmicspork/tracon/issues/347)) ([a48a38e](https://github.com/cosmicspork/tracon/commit/a48a38eaf10fa27587c17ef45277f27a7e3dfa75))
* **mcp:** send brokered writes exactly as approved ([#345](https://github.com/cosmicspork/tracon/issues/345)) ([14dbbc1](https://github.com/cosmicspork/tracon/commit/14dbbc1090c49cb06102cf67f0f329b94161d14a))
* **publish:** publish exactly the approved description and comment ([#346](https://github.com/cosmicspork/tracon/issues/346)) ([f097af9](https://github.com/cosmicspork/tracon/commit/f097af96939a0ea41e077b529449c8fddbac67f4))
* **review:** report changed files, not changed lines, from submit_review ([#344](https://github.com/cosmicspork/tracon/issues/344)) ([218e32c](https://github.com/cosmicspork/tracon/commit/218e32cd6b876aa3cedc82667dbe2f3577bf51eb))
* **service:** reload the LaunchAgent on restart so an updated binary starts ([#342](https://github.com/cosmicspork/tracon/issues/342)) ([bd1b504](https://github.com/cosmicspork/tracon/commit/bd1b504f2bb9fac5bddc32f43c097fd5f4fc43e0))

## [0.26.1](https://github.com/cosmicspork/tracon/compare/v0.26.0...v0.26.1) (2026-10-05)


### Bug Fixes

* **review:** read a mirrored review without judging it by this node's disk ([#340](https://github.com/cosmicspork/tracon/issues/340)) ([1dae6d9](https://github.com/cosmicspork/tracon/commit/1dae6d94dd5431cbef2eb57198120389ca7bdf91))

## [0.26.0](https://github.com/cosmicspork/tracon/compare/v0.25.0...v0.26.0) (2026-10-04)


### Features

* **gateway:** give each egress client its own grant ([#319](https://github.com/cosmicspork/tracon/issues/319)) ([8a6fe21](https://github.com/cosmicspork/tracon/commit/8a6fe21aab79d33b4d53de688b75567b72a2e35a))
* **policy:** ask less, and refuse Claude Code settings carried by the workspace ([#313](https://github.com/cosmicspork/tracon/issues/313)) ([ef688a4](https://github.com/cosmicspork/tracon/commit/ef688a411dede37235491887e737b4479a74e55d))
* **policy:** let the boundary contain execution, ask about what leaves ([#337](https://github.com/cosmicspork/tracon/issues/337)) ([de08a34](https://github.com/cosmicspork/tracon/commit/de08a3416244355547c877c14f41d1fbe796d454))
* **repo:** build a repository's toolchain image from its default-branch Dockerfile ([#317](https://github.com/cosmicspork/tracon/issues/317)) ([2c1c1d1](https://github.com/cosmicspork/tracon/commit/2c1c1d14ecc804e018eb8ef5885d42cdcf761468))
* **review:** prepare once per candidate, in a cache no other candidate wrote ([#321](https://github.com/cosmicspork/tracon/issues/321)) ([5dfc9b3](https://github.com/cosmicspork/tracon/commit/5dfc9b3c5f59fc12a5840418b353516da443f4a0))
* **review:** run required checks in the repository's own environment ([#314](https://github.com/cosmicspork/tracon/issues/314)) ([5a2bcd4](https://github.com/cosmicspork/tracon/commit/5a2bcd4d15b3379e4b5571311e4106360be39d7a))
* **session:** open a repository's registries to its sessions ([#320](https://github.com/cosmicspork/tracon/issues/320)) ([120a399](https://github.com/cosmicspork/tracon/commit/120a3993361254cff665eace6b39c714b6e2856c))
* **session:** run a Claude session in its repository's image ([#318](https://github.com/cosmicspork/tracon/issues/318)) ([ead490c](https://github.com/cosmicspork/tracon/commit/ead490ce0aeb2431623ca3f3e15f90b620a9ac21))
* **settings:** the repository table in Settings and the CLI ([#323](https://github.com/cosmicspork/tracon/issues/323)) ([815a7f3](https://github.com/cosmicspork/tracon/commit/815a7f3663b3f62fd438de97fcbb74599e686b6e))


### Bug Fixes

* **adapter:** record a Claude Code tool's output in the session ledger ([#336](https://github.com/cosmicspork/tracon/issues/336)) ([275e23f](https://github.com/cosmicspork/tracon/commit/275e23f8e47a5dda648656433a1ae892bf479d7c))
* **config:** stop concurrent node.toml edits losing each other ([#329](https://github.com/cosmicspork/tracon/issues/329)) ([62ca620](https://github.com/cosmicspork/tracon/commit/62ca620b50b66a11440649801a4f7b06a2464ae0))
* **runner:** keep a run's own loopback off the proxy ([#322](https://github.com/cosmicspork/tracon/issues/322)) ([b4ce123](https://github.com/cosmicspork/tracon/commit/b4ce1235eadaf7ce7fa40ca88da61ea7e8df3101))
* **session:** let a harness ride out the retries it bounds itself before the watchdog pauses ([#311](https://github.com/cosmicspork/tracon/issues/311)) ([55c173b](https://github.com/cosmicspork/tracon/commit/55c173bb4e46e6cb4acf57f99d1755c409c7c358))
* **spa:** leave a verdict's navigation to whoever is still on the review ([#333](https://github.com/cosmicspork/tracon/issues/333)) ([856bfe1](https://github.com/cosmicspork/tracon/commit/856bfe184729ece07d445ca524002ca7bd06d398))
* **test:** let review fixtures plant replace refs inside a session ([#335](https://github.com/cosmicspork/tracon/issues/335)) ([b980c11](https://github.com/cosmicspork/tracon/commit/b980c1149e21cac07a70ea6e240dd295d7dea3d0))
* **usage:** charge new work, not cache reads, and settle a turn the session is stopped under ([#315](https://github.com/cosmicspork/tracon/issues/315)) ([0c9b76f](https://github.com/cosmicspork/tracon/commit/0c9b76fbc6f022b63c9da83f2358486226d084f2))
* **workspace:** export a workspace as Git sees it ([#316](https://github.com/cosmicspork/tracon/issues/316)) ([962d109](https://github.com/cosmicspork/tracon/commit/962d109c81b6d988164f69e6752aefa5db061e51))

## [0.25.0](https://github.com/cosmicspork/tracon/compare/v0.24.0...v0.25.0) (2026-09-30)


### Features

* **harness:** derive each session's harness from the credential its model runs on ([#309](https://github.com/cosmicspork/tracon/issues/309)) ([8e2a804](https://github.com/cosmicspork/tracon/commit/8e2a8044e015c58debbdafeeee9a69ade5b8f0ef))
* **harness:** run each session on the harness it names, with an image for every supported one ([#307](https://github.com/cosmicspork/tracon/issues/307)) ([70992d8](https://github.com/cosmicspork/tracon/commit/70992d8b5c8ce91a0667a4fe80be2f2d97558ead))
* **harness:** show which harness each model runs on, and let an either-way model choose ([#310](https://github.com/cosmicspork/tracon/issues/310)) ([d022cd0](https://github.com/cosmicspork/tracon/commit/d022cd04e0393e7b644cd666fd9d933310f26fe6))
* **opencode:** drive sessions over the v1 routes, where the node's MCP tools reach the model ([#306](https://github.com/cosmicspork/tracon/issues/306)) ([5165202](https://github.com/cosmicspork/tracon/commit/5165202f03abfb9422c6015661653b8a8c92904a))


### Bug Fixes

* **criteria:** record an omitted provenance as the inferred the tool promises ([#299](https://github.com/cosmicspork/tracon/issues/299)) ([2081699](https://github.com/cosmicspork/tracon/commit/2081699596f4c09f2e234d87ab0dee38d6d5442c))

## [0.24.0](https://github.com/cosmicspork/tracon/compare/v0.23.1...v0.24.0) (2026-09-29)


### Features

* **criteria:** bind acceptance criteria to checks, scenarios, observations and verdicts ([#290](https://github.com/cosmicspork/tracon/issues/290)) ([db81c6a](https://github.com/cosmicspork/tracon/commit/db81c6a9b5d07cddf9874be4476e1ad4bd0ad571))
* **mcp:** read and answer forge review threads ([#298](https://github.com/cosmicspork/tracon/issues/298)) ([9dc2a61](https://github.com/cosmicspork/tracon/commit/9dc2a61750db7a3d62d5d25ec96bcbec7c1dc396))
* **review:** update an existing pull or merge request from the review gate ([#297](https://github.com/cosmicspork/tracon/issues/297)) ([812acbb](https://github.com/cosmicspork/tracon/commit/812acbb088958890927f9e47271d89dec98819d3))


### Bug Fixes

* **kubernetes:** let the node's pod reach an OpenCode harness, and nothing else ([#294](https://github.com/cosmicspork/tracon/issues/294)) ([99767f7](https://github.com/cosmicspork/tracon/commit/99767f7141d4362970b43653260fde6df5a756d7))
* **mcp:** route job_play and pipeline_list_by_sha to their handler ([#296](https://github.com/cosmicspork/tracon/issues/296)) ([a352f2d](https://github.com/cosmicspork/tracon/commit/a352f2d4f8a716c0fd0861368217d9a081ac0339))
* **spa:** make the desktop Check for updates button actually check ([#293](https://github.com/cosmicspork/tracon/issues/293)) ([ec5f68a](https://github.com/cosmicspork/tracon/commit/ec5f68a33e389514a9b1f5d9afbad3896ff4463c))

## [0.23.1](https://github.com/cosmicspork/tracon/compare/v0.23.0...v0.23.1) (2026-09-29)


### Bug Fixes

* **claude:** let a call to the node's MCP server outlast an operator's answer ([#289](https://github.com/cosmicspork/tracon/issues/289)) ([68b8e60](https://github.com/cosmicspork/tracon/commit/68b8e60e5f99a49caafa6d99de913eaf1bfdde0a))
* **claude:** route Claude Code's permission asks to the node over stdio ([#286](https://github.com/cosmicspork/tracon/issues/286)) ([d7e7e62](https://github.com/cosmicspork/tracon/commit/d7e7e62ffdea9e1c94ea5e84b9ed8d3b557b0315))
* **claude:** send Claude Code the model as Anthropic names it, and re-probe models once the boundary passes ([#284](https://github.com/cosmicspork/tracon/issues/284)) ([76f0722](https://github.com/cosmicspork/tracon/commit/76f0722cd7f8adaaa54b9ca70f8dd275d6898627))
* **compose:** refuse execute before writing an item that cannot have a plan ([#280](https://github.com/cosmicspork/tracon/issues/280)) ([f6b1420](https://github.com/cosmicspork/tracon/commit/f6b1420ae228d96d3b2b83232cf69e1b42e8b311))
* **config:** offer the ChatGPT subscription only models it serves ([#279](https://github.com/cosmicspork/tracon/issues/279)) ([3150213](https://github.com/cosmicspork/tracon/commit/3150213cf859808b6ca7212588e4dc60759d3c76))
* **config:** save only what changed, so a default is never frozen into node.toml ([#292](https://github.com/cosmicspork/tracon/issues/292)) ([cfa4b1a](https://github.com/cosmicspork/tracon/commit/cfa4b1a7ea4968c299cef0ae44bc081439aa3c8f))
* **gateway:** ask providers for uncompressed responses so refusals are readable ([#285](https://github.com/cosmicspork/tracon/issues/285)) ([29e33ce](https://github.com/cosmicspork/tracon/commit/29e33ce70ae709db086c16997a9090065ba04235))
* **gateway:** bound model streams by silence, not total time ([#274](https://github.com/cosmicspork/tracon/issues/274)) ([77dfd82](https://github.com/cosmicspork/tracon/commit/77dfd8234c2100ad1bd9a8582e02fa1d80143a26))
* **opencode:** answer the native app's two startup reads instead of refusing them ([#277](https://github.com/cosmicspork/tracon/issues/277)) ([2f04fca](https://github.com/cosmicspork/tracon/commit/2f04fcac29583ae6a5210de32752fc21b48dbdfe))
* **opencode:** give the session runner the node's config, tools and orientation, and refuse an ungated launch ([#281](https://github.com/cosmicspork/tracon/issues/281)) ([c7640ff](https://github.com/cosmicspork/tracon/commit/c7640fffcaf36d55b7ef4298b13a55d08c990b13))
* **opencode:** stage manifest skills where both halves find them, and say what to do about a configured repo ([#282](https://github.com/cosmicspork/tracon/issues/282)) ([c48e9d6](https://github.com/cosmicspork/tracon/commit/c48e9d6e771ada2336d01daaf334efba87592823))
* **opencode:** stage the config directory's .gitignore so the sealed mount is never written ([#283](https://github.com/cosmicspork/tracon/issues/283)) ([7cc66dc](https://github.com/cosmicspork/tracon/commit/7cc66dcb352f03d7f9fbbf0b69a9a583fc85f889))
* **policy:** let a review or report's prose name what a deny rule guards ([#273](https://github.com/cosmicspork/tracon/issues/273)) ([3c3f91c](https://github.com/cosmicspork/tracon/commit/3c3f91c08b0224b8b8f71c80af2a942c9419961a))
* **runner:** leave a staged file mount alone when preparing a Kubernetes pod's volume ([#291](https://github.com/cosmicspork/tracon/issues/291)) ([aab0897](https://github.com/cosmicspork/tracon/commit/aab08971acb24059c870a6fd953631190bde8bbd))
* **session:** end a harness turn on silence, not after twenty minutes of work ([#288](https://github.com/cosmicspork/tracon/issues/288)) ([9070bbf](https://github.com/cosmicspork/tracon/commit/9070bbf384918acc5d64964a57d2c86748d37299))
* **session:** let the node's own MCP tools through the harness's ask; the node decides them when called ([#287](https://github.com/cosmicspork/tracon/issues/287)) ([95baa33](https://github.com/cosmicspork/tracon/commit/95baa332dc6cc284bb53d60556cf4d50304c8478))
* **session:** record a failed step as an error, not a refusal ([#278](https://github.com/cosmicspork/tracon/issues/278)) ([b356551](https://github.com/cosmicspork/tracon/commit/b35655128543de873e2b79aac3aa7031abd446b5))
* **workspace:** overlay a checkout without what its ignore rules exclude ([#275](https://github.com/cosmicspork/tracon/issues/275)) ([5607020](https://github.com/cosmicspork/tracon/commit/5607020d9bdec7adefea72e1be99cc60c8b390c2))

## [0.23.0](https://github.com/cosmicspork/tracon/compare/v0.22.0...v0.23.0) (2026-09-28)


### Features

* **external:** give each connected agent its own session ([#270](https://github.com/cosmicspork/tracon/issues/270)) ([90e6fb7](https://github.com/cosmicspork/tracon/commit/90e6fb7291f969cf0ae52d0e842039179c7b49b3))
* **external:** stop and clear broker access per channel from the GUI and CLI ([#268](https://github.com/cosmicspork/tracon/issues/268)) ([85cae38](https://github.com/cosmicspork/tracon/commit/85cae38929f2e1195e65e1818a015b520b514b48))
* offer a reload when the node runs a newer interface ([#260](https://github.com/cosmicspork/tracon/issues/260)) ([3ce84d4](https://github.com/cosmicspork/tracon/commit/3ce84d4a566920c55a9a43c05f5f8e7a85e3e72a))
* **providers:** choose and edit a sign-in's channels ([#259](https://github.com/cosmicspork/tracon/issues/259)) ([cd553e7](https://github.com/cosmicspork/tracon/commit/cd553e72d521483aa8a8214164fa49e2643d3657))
* reclaim runtime storage whose owner is over ([#266](https://github.com/cosmicspork/tracon/issues/266)) ([46df837](https://github.com/cosmicspork/tracon/commit/46df83733ef0dd8302cba7dfc17f762339d70e5b))
* **review:** raise the submission cap to 10k lines and 200 files ([#269](https://github.com/cosmicspork/tracon/issues/269)) ([1a8be3f](https://github.com/cosmicspork/tracon/commit/1a8be3fee96787b0b84667d6f2bef10177af0763))


### Bug Fixes

* **cli:** accept the short work ids that ls prints ([#261](https://github.com/cosmicspork/tracon/issues/261)) ([823b079](https://github.com/cosmicspork/tracon/commit/823b079d1123501bc179ec0ef3868588beaa892c))
* **cli:** print memory ids in full and accept a unique prefix in rm ([#262](https://github.com/cosmicspork/tracon/issues/262)) ([0453943](https://github.com/cosmicspork/tracon/commit/04539436cc0acedec311d2944d444b87c08178fc))
* **external:** withdraw a card whose caller hung up, and log the call as abandoned ([#272](https://github.com/cosmicspork/tracon/issues/272)) ([3db6dc6](https://github.com/cosmicspork/tracon/commit/3db6dc6acd88f15b6eb82bda327b9536c15687a1))
* **publish:** drop glab's nonexistent --no-squash-before-merge flag ([#271](https://github.com/cosmicspork/tracon/issues/271)) ([33db9bd](https://github.com/cosmicspork/tracon/commit/33db9bd0cb9d6f9b09d61ebb0b6877b1ffc591dc))
* **spa:** grow the review body to fit what it holds ([#265](https://github.com/cosmicspork/tracon/issues/265)) ([cbf7867](https://github.com/cosmicspork/tracon/commit/cbf78674baceeb31155f9013ac857352ff275b6a))
* **spa:** open list screens on the node's default channel ([#257](https://github.com/cosmicspork/tracon/issues/257)) ([e40cdc4](https://github.com/cosmicspork/tracon/commit/e40cdc46cb4da8d96ea0c25481ac72d6d9e6b641))


### Performance Improvements

* **review:** snapshot a candidate with two git processes, not two per file ([#267](https://github.com/cosmicspork/tracon/issues/267)) ([63af708](https://github.com/cosmicspork/tracon/commit/63af708ac81c0b1bde474c20162de3b204e73f8d))

## [0.22.0](https://github.com/cosmicspork/tracon/compare/v0.21.0...v0.22.0) (2026-09-26)


### Features

* **context:** let the operator select what every attempt at an item starts with ([#256](https://github.com/cosmicspork/tracon/issues/256)) ([af0991b](https://github.com/cosmicspork/tracon/commit/af0991bb711ca2a006a991715fb367be996daeae))


### Bug Fixes

* finish first-task onboarding ([#254](https://github.com/cosmicspork/tracon/issues/254)) ([9f0be75](https://github.com/cosmicspork/tracon/commit/9f0be75d4004454c63719aa9cc61b6fd4134695f))

## [0.21.0](https://github.com/cosmicspork/tracon/compare/v0.20.0...v0.21.0) (2026-09-22)


### Features

* **brief:** record who said what a work item is for ([#243](https://github.com/cosmicspork/tracon/issues/243)) ([6ccea84](https://github.com/cosmicspork/tracon/commit/6ccea849b90cd88c209f468a55e31f9d3828aa79))
* pin documents into orientation, make memory promotion editable ([#252](https://github.com/cosmicspork/tracon/issues/252)) ([1b814b6](https://github.com/cosmicspork/tracon/commit/1b814b68c0d3137643ba2bb5159a3f24d06a6015))
* **providers:** declare models from OpenCode's own catalogue, not a hardcoded list ([#250](https://github.com/cosmicspork/tracon/issues/250)) ([8bb15c6](https://github.com/cosmicspork/tracon/commit/8bb15c6e7347a595ae17a6b4bddf28a3f21b35d2))
* **providers:** declare the current models for the built-in providers by default ([#246](https://github.com/cosmicspork/tracon/issues/246)) ([18e0cb0](https://github.com/cosmicspork/tracon/commit/18e0cb08f6f3e7715acc448ba4457680b92d0cb0))
* redesign Connections around an add-a-provider flow ([#251](https://github.com/cosmicspork/tracon/issues/251)) ([62c224b](https://github.com/cosmicspork/tracon/commit/62c224b6c6f90bde3e779e01d3cd173c3344db14))
* **settings:** edit each provider's declared models from the Connections pane ([#247](https://github.com/cosmicspork/tracon/issues/247)) ([63b5114](https://github.com/cosmicspork/tracon/commit/63b51149197d1477ed2bd690c2c40780a2c5806d))


### Bug Fixes

* **harness:** make real sessions start and reach their providers on both harnesses ([#245](https://github.com/cosmicspork/tracon/issues/245)) ([5e8a06a](https://github.com/cosmicspork/tracon/commit/5e8a06a74ae5c96f8d583f1ec94c6c74185ef2a9))
* **orientation:** separate tracon's own orientation from the operator's notes ([#248](https://github.com/cosmicspork/tracon/issues/248)) ([b3c42b1](https://github.com/cosmicspork/tracon/commit/b3c42b16b5652c0db6d72377bf6714aeb9433a68))
* **spa:** show API-key providers in Connections, promoted memories in the browse view ([#253](https://github.com/cosmicspork/tracon/issues/253)) ([b60bbe3](https://github.com/cosmicspork/tracon/commit/b60bbe300509affa2ce1f3b4af9892967d24b37c))

## [0.20.0](https://github.com/cosmicspork/tracon/compare/v0.19.0...v0.20.0) (2026-09-18)


### Features

* **spa:** re-probe the model catalogue, counted per provider ([#241](https://github.com/cosmicspork/tracon/issues/241)) ([c71cb61](https://github.com/cosmicspork/tracon/commit/c71cb61684c499118e443c4a576adad1d908ecfd))

## [0.19.0](https://github.com/cosmicspork/tracon/compare/v0.18.0...v0.19.0) (2026-09-17)


### Features

* **attention:** count actionable decisions, and say what each request is for ([#239](https://github.com/cosmicspork/tracon/issues/239)) ([b60b87f](https://github.com/cosmicspork/tracon/commit/b60b87ff06aad411b2db6819916ee08ab3c180c6))
* **authority:** let the gate explain itself, in the terms the task is in ([#240](https://github.com/cosmicspork/tracon/issues/240)) ([f9343bc](https://github.com/cosmicspork/tracon/commit/f9343bcc72132faca8bce19694ab847f6e4fba82))
* **orientation:** reserve a session's context for its task before its guides ([#236](https://github.com/cosmicspork/tracon/issues/236)) ([47fb192](https://github.com/cosmicspork/tracon/commit/47fb192b20fd1bf8e74a5732049e90a4b4fa7c20))
* **review:** bind every verdict to the revision the operator inspected ([#234](https://github.com/cosmicspork/tracon/issues/234)) ([3286f5b](https://github.com/cosmicspork/tracon/commit/3286f5b2fbaab832bef9b33e956b1959811d3772))


### Bug Fixes

* normalize managed harness permissions ([#238](https://github.com/cosmicspork/tracon/issues/238)) ([29c4134](https://github.com/cosmicspork/tracon/commit/29c413428683ceb30c2ac3efd2db966679e71cad))

## [0.18.0](https://github.com/cosmicspork/tracon/compare/v0.17.0...v0.18.0) (2026-09-15)


### Features

* **mesh:** sign in once for the mesh and renew shared credentials by claim ([#233](https://github.com/cosmicspork/tracon/issues/233)) ([6cc0747](https://github.com/cosmicspork/tracon/commit/6cc07477ec38459604055a3c97ed26492312aae3))
* **providers:** sign in to Anthropic and ChatGPT subscriptions natively ([#230](https://github.com/cosmicspork/tracon/issues/230)) ([cb23cb5](https://github.com/cosmicspork/tracon/commit/cb23cb5e0f546aa5642b1254f45eeac94381a3fc))

## [0.17.0](https://github.com/cosmicspork/tracon/compare/v0.16.2...v0.17.0) (2026-09-15)


### Features

* group settings into cards and move desktop preferences into Settings ([#227](https://github.com/cosmicspork/tracon/issues/227)) ([fa65008](https://github.com/cosmicspork/tracon/commit/fa650082722a33a411733c2f2b54836c1820d4c6))


### Bug Fixes

* **providers:** submit the pasted Anthropic code, sign in to Codex by device code, hide API-key-only cards ([#228](https://github.com/cosmicspork/tracon/issues/228)) ([474c4c8](https://github.com/cosmicspork/tracon/commit/474c4c8f8ee8b51c1ffad8e73f671622c60730e3))

## [0.16.2](https://github.com/cosmicspork/tracon/compare/v0.16.1...v0.16.2) (2026-09-15)


### Bug Fixes

* stop forcing Secure on the loopback operator cookie ([#225](https://github.com/cosmicspork/tracon/issues/225)) ([377aeda](https://github.com/cosmicspork/tracon/commit/377aedaa2d006e7379ca2e3009328e4ada336aaa))

## [0.16.1](https://github.com/cosmicspork/tracon/compare/v0.16.0...v0.16.1) (2026-09-14)


### Bug Fixes

* **desktop:** migrate an omp node.toml and surface a failing node service ([#223](https://github.com/cosmicspork/tracon/issues/223)) ([566b018](https://github.com/cosmicspork/tracon/commit/566b01863383b40e145fb5f812ee07e3b5cf1803))
* **desktop:** remove Apple code signing from macOS updates and releases ([#222](https://github.com/cosmicspork/tracon/issues/222)) ([419d971](https://github.com/cosmicspork/tracon/commit/419d9716e6c73daa42b5d0f9cfbb10a67283c029))

## [0.16.0](https://github.com/cosmicspork/tracon/compare/v0.15.1...v0.16.0) (2026-09-14)


### ⚠ BREAKING CHANGES

* the omp harness is gone. `[harness] id = "omp"` is refused at startup with the migration path; its adapter, image, release job, ACP stdio layer, provider wiring and catalogue denylist are removed. Sessions it ran are archived read-only by `tracon session archive-legacy`, keeping their harness identity, transcripts, evidence and workspaces, and are carried forward with `tracon session reopen <id> --harness opencode`.

### Features

* **adapter:** drive OpenCode v1.18.30 through its server API with a sealed launch environment ([#193](https://github.com/cosmicspork/tracon/issues/193)) ([6e1695c](https://github.com/cosmicspork/tracon/commit/6e1695c1bc16c597981e1347a411e33f8ed721bb))
* **desktop:** an unprivileged window for the OpenCode UI, navigable only to its origin ([#205](https://github.com/cosmicspork/tracon/issues/205)) ([8b85729](https://github.com/cosmicspork/tracon/commit/8b85729e4281d36ef53e2b11bb09264c0c050fe5))
* **gateway:** mediate OpenCode's native API per session, deny by default, ask-only permissions ([#195](https://github.com/cosmicspork/tracon/issues/195)) ([192f910](https://github.com/cosmicspork/tracon/commit/192f9102e398a0df0b7fa886b817e87cf2c48e05))
* **gateway:** PTY as an explicit terminal capability with owner-bound tickets and a bounded proxy ([#207](https://github.com/cosmicspork/tracon/issues/207)) ([94e8429](https://github.com/cosmicspork/tracon/commit/94e8429de4b22d5d09d905d43995a74d47e1c538))
* **http:** serve OpenCode's native UI from its own origin behind a single-use bootstrap ([#206](https://github.com/cosmicspork/tracon/issues/206)) ([8eefbd4](https://github.com/cosmicspork/tracon/commit/8eefbd4a830c1a5968d765913fef99d3888be7ab))
* **mesh:** bounded encrypted owner streams over the hub for remote sessions ([#215](https://github.com/cosmicspork/tracon/issues/215)) ([21bab7c](https://github.com/cosmicspork/tracon/commit/21bab7c8ea5376dc93e01afeaadc01b8ef077abe))
* **operator:** unify administration and first-task workflows ([#208](https://github.com/cosmicspork/tracon/issues/208)) ([9b3fe1a](https://github.com/cosmicspork/tracon/commit/9b3fe1aa883d440daf5f12d4864a858ef9d720eb))
* **providers:** log in to an Anthropic subscription through claude setup-token ([#190](https://github.com/cosmicspork/tracon/issues/190)) ([15868ca](https://github.com/cosmicspork/tracon/commit/15868ca0eabc87d8c684d49502c2d8100f7aa119))
* **qa:** deploy candidates to a QA target through a brokered command, for Laravel Cloud and the like ([#218](https://github.com/cosmicspork/tracon/issues/218)) ([9f73d8f](https://github.com/cosmicspork/tracon/commit/9f73d8f7609c641551cb1aeb35d813992b022f39))
* retire the omp harness — OpenCode primary, Claude Code retained, legacy sessions archived ([#216](https://github.com/cosmicspork/tracon/issues/216)) ([069cfb1](https://github.com/cosmicspork/tracon/commit/069cfb17efd701328617f054450aea8798152b8b))
* **runtime:** bake LSP, formatters, and the plugin cache; reject egress; reap harness children ([#202](https://github.com/cosmicspork/tracon/issues/202)) ([9ab28cf](https://github.com/cosmicspork/tracon/commit/9ab28cfeeaaa24d93b595577ae68c8a0f9e92818))
* **session:** a node-owned launch manifest for skills, prompts, and approved plugins ([#203](https://github.com/cosmicspork/tracon/issues/203)) ([456a0ee](https://github.com/cosmicspork/tracon/commit/456a0ee596b69a76b8812fb127fca09606fe8661))
* **session:** durable OpenCode identity mapping, idempotent ingestion, and reconciliation ([#196](https://github.com/cosmicspork/tracon/issues/196)) ([244bbbd](https://github.com/cosmicspork/tracon/commit/244bbbd981f7639a3444e0dd73a4100f6bb7329a))
* **session:** quiesced backups, migration on a clone, and generation-gated restore for OpenCode state ([#204](https://github.com/cosmicspork/tracon/issues/204)) ([705bfc1](https://github.com/cosmicspork/tracon/commit/705bfc1ee3ebdafe101ac6f5c13663a9e1bb30b0))
* **session:** reconcile harness and gateway usage per turn and keep unsent prompts on the node ([#197](https://github.com/cosmicspork/tracon/issues/197)) ([dcd7280](https://github.com/cosmicspork/tracon/commit/dcd7280f3d2bf5040ee724b0ce654708af0f4b03))
* **spa:** keep the native OpenCode view inside the installed app ([#210](https://github.com/cosmicspork/tracon/issues/210)) ([b3038af](https://github.com/cosmicspork/tracon/commit/b3038af7dc648f82a94d478ae0fc5cfe1922c542))
* **ui:** capture the native UI route trace, prove unknown mutations fail closed, and install the pinned bundle ([#211](https://github.com/cosmicspork/tracon/issues/211)) ([26cc5e5](https://github.com/cosmicspork/tracon/commit/26cc5e5b6c615b9494dadb2096be5293e4bd7e29))


### Bug Fixes

* **gateway:** adversarial run against the mediated OpenCode API and per-session state isolation ([#198](https://github.com/cosmicspork/tracon/issues/198)) ([7a7053a](https://github.com/cosmicspork/tracon/commit/7a7053ae6efaa00520fb59b710d8b73b3b6285e6))
* **gateway:** prove OpenCode provider traffic stays inside the gateway allowlist and is counted ([#199](https://github.com/cosmicspork/tracon/issues/199)) ([9014e8a](https://github.com/cosmicspork/tracon/commit/9014e8aea11927c3a9d2df30cf00ce8b1473b52a))
* **gateway:** synthesise a session-scoped global event stream so the native UI sees permissions ([#217](https://github.com/cosmicspork/tracon/issues/217)) ([4e6ebbf](https://github.com/cosmicspork/tracon/commit/4e6ebbff52ba569426342aea7a47b25fa5202f73))
* **providers:** make the IPv6 collision test independent of macOS socket teardown timing ([#220](https://github.com/cosmicspork/tracon/issues/220)) ([d805d79](https://github.com/cosmicspork/tracon/commit/d805d79d87c4cc6e6cfdef05261562ed2abd8899))
* **providers:** stop the callback listener tests racing on loopback ports ([#194](https://github.com/cosmicspork/tracon/issues/194)) ([ee87a32](https://github.com/cosmicspork/tracon/commit/ee87a32bf458b213d75b17d63f5b53f09570cc27))
* **release:** ship an unsigned macOS bundle when Apple credentials are absent ([#192](https://github.com/cosmicspork/tracon/issues/192)) ([0956429](https://github.com/cosmicspork/tracon/commit/0956429bd9463533f44f91f017fb43376909d425))

## [0.15.1](https://github.com/cosmicspork/tracon/compare/v0.15.0...v0.15.1) (2026-09-13)


### Bug Fixes

* **adapter:** pin harness versions, record per-session compatibility, and refuse unsupported protocols ([#187](https://github.com/cosmicspork/tracon/issues/187)) ([0efd8e7](https://github.com/cosmicspork/tracon/commit/0efd8e79dc26e7785877ae381632b82f769bd09b))
* **desktop:** verify process identity before adoption and signalling ([#177](https://github.com/cosmicspork/tracon/issues/177)) ([dff9689](https://github.com/cosmicspork/tracon/commit/dff968920cd75f315b9914ccddb5e7972283b534))
* **enroll:** authenticate the signing and encryption key binding before handing off channel keys ([#179](https://github.com/cosmicspork/tracon/issues/179)) ([9162b21](https://github.com/cosmicspork/tracon/commit/9162b2194bca9f05debf8cbee82556791ce688dd))
* **gateway:** allow only inference methods and paths through the credentialed proxy ([#182](https://github.com/cosmicspork/tracon/issues/182)) ([6babb42](https://github.com/cosmicspork/tracon/commit/6babb42069a0a3869bc78396dd3910d616c2ae3d))
* **http:** reject null-origin operator requests and preflight explicit models on create ([#176](https://github.com/cosmicspork/tracon/issues/176)) ([ea0c0e1](https://github.com/cosmicspork/tracon/commit/ea0c0e149d5b1292a0a040d507bd94e678ad6f61))
* **providers:** make the credential lift and callback listener tests deterministic ([#183](https://github.com/cosmicspork/tracon/issues/183)) ([b88c000](https://github.com/cosmicspork/tracon/commit/b88c000227db4c27ca2d05d0eff2c3cf8e547d3f))
* **publish:** recover interrupted publication idempotently and broker every network git credential ([#184](https://github.com/cosmicspork/tracon/issues/184)) ([4d23054](https://github.com/cosmicspork/tracon/commit/4d23054c9a66fff4fae94c4b0970a3eb3061bb85))
* **review:** bind prototype builds and every check record to the captured candidate tree ([#188](https://github.com/cosmicspork/tracon/issues/188)) ([74df5cc](https://github.com/cosmicspork/tracon/commit/74df5cc9cb4188c8bf805a651e3697a0ee2159b3))
* **session:** guard terminal states against cancellation races, stalled startup, and late completions ([#185](https://github.com/cosmicspork/tracon/issues/185)) ([2b1baab](https://github.com/cosmicspork/tracon/commit/2b1baab09d449f6b5eb9adb984bd233a79351c6b))
* **session:** surface repetition as a signal and keep reports and notifications from pausing or asking ([#186](https://github.com/cosmicspork/tracon/issues/186)) ([e95a62b](https://github.com/cosmicspork/tracon/commit/e95a62b8520b431324752532e221313a93863214))
* **workspace:** harden Git metadata handling in captured and published trees ([#180](https://github.com/cosmicspork/tracon/issues/180)) ([aad3342](https://github.com/cosmicspork/tracon/commit/aad3342b3d0b7a5a8f7dff91a6f3dd112af4676c))

## [0.15.0](https://github.com/cosmicspork/tracon/compare/v0.14.0...v0.15.0) (2026-09-12)


### Features

* **boundary:** images carry a definitions digest so stale ones rebuild ([2e32a59](https://github.com/cosmicspork/tracon/commit/2e32a5907d5624c55b991c9b171edc9cdbdb6ddc))
* **boundary:** images carry a definitions digest so stale ones rebuild ([2a8afa3](https://github.com/cosmicspork/tracon/commit/2a8afa393b6bc15fd86adcbbb8a5ec4281502ccd))
* candidate-bound QA verification and repository-derived prototypes ([#162](https://github.com/cosmicspork/tracon/issues/162)) ([d27c54d](https://github.com/cosmicspork/tracon/commit/d27c54d490f9056b737c50ec0ee2e4d594f614ca))
* continuity transfers and optional hub rollups ([#161](https://github.com/cosmicspork/tracon/issues/161)) ([5d5bd52](https://github.com/cosmicspork/tracon/commit/5d5bd5278670db1be4252569de06c2301a8af60b))
* **corpus:** add HTML documents and interactive previews ([fb68a63](https://github.com/cosmicspork/tracon/commit/fb68a634a25072b369d8e514f466406d6699c391))
* **desktop:** after an app update the CLI and the service move to the new node ([b5f7b8b](https://github.com/cosmicspork/tracon/commit/b5f7b8bd250514feff847b2a1f28219cf4d9991a))
* **desktop:** after an app update the CLI and the service move to the new node ([92391c1](https://github.com/cosmicspork/tracon/commit/92391c1e093b49ef37694aa8d7a61ef6094d62ed))
* **desktop:** the node runs under the user service; the app installs and manages it ([9ddcd20](https://github.com/cosmicspork/tracon/commit/9ddcd206dc80c51c7d26d7c85a206cd337949e71))
* **desktop:** the node runs under the user service; the app installs and manages it ([989d65e](https://github.com/cosmicspork/tracon/commit/989d65e5461a5aa75253a5c93c10f23696d2afae))
* **docs:** archived documents ([e0ce6f9](https://github.com/cosmicspork/tracon/commit/e0ce6f9f27e63f2f99937317a60cc81563a7a017))
* **docs:** archived documents ([92aea75](https://github.com/cosmicspork/tracon/commit/92aea7582af2c67091623d851ee0a6dd9a1adbfc))
* **docs:** export the corpus to a directory on a timer ([fdcb458](https://github.com/cosmicspork/tracon/commit/fdcb458b5c12ffe82d1eb750c057f5c175afd06f))
* **docs:** export the corpus to a directory on a timer ([12e3e43](https://github.com/cosmicspork/tracon/commit/12e3e4330fd65cfdd189f35a04ea9cfb3bbcce2f))
* immutable candidate evidence for review ([#160](https://github.com/cosmicspork/tracon/issues/160)) ([4269178](https://github.com/cosmicspork/tracon/commit/426917819f3b30e9cdfc7320116e9a03b746ae1c))
* **metrics:** measure time to verified work, setup failures, and waiting ([#155](https://github.com/cosmicspork/tracon/issues/155)) ([22d55a7](https://github.com/cosmicspork/tracon/commit/22d55a7ee94b8d7a996ad9982c5814c70af819ee))
* **onboarding:** put local runtime readiness first ([#153](https://github.com/cosmicspork/tracon/issues/153)) ([fdc585e](https://github.com/cosmicspork/tracon/commit/fdc585e6806d50ad5740a6ac9aac9cf97b1b35f4))
* operator intervention tools ([#154](https://github.com/cosmicspork/tracon/issues/154)) ([b42b5b6](https://github.com/cosmicspork/tracon/commit/b42b5b6adef035edc441041d7172bf681eb97429))
* optional workflow and real pause/stop controls ([#159](https://github.com/cosmicspork/tracon/issues/159)) ([ae258ef](https://github.com/cosmicspork/tracon/commit/ae258ef921b8d8fbc5aec42d5be4ffe6e763a8a0))
* **permissions:** edit a brokered tool call's arguments on its card ([08f1350](https://github.com/cosmicspork/tracon/commit/08f1350aa5755d93c4a4d3442a676b6fdaf430ad))
* **permissions:** edit a brokered tool call's arguments on its card ([a3d26f3](https://github.com/cosmicspork/tracon/commit/a3d26f38d2def6563e373a59161e5ff8854a6d2b))
* **policy:** argument-scoped allow rules; bundle v6 ([15427ce](https://github.com/cosmicspork/tracon/commit/15427ce807675bd68ecfe286f058fecb607097c3))
* **policy:** argument-scoped allow rules; bundle v6 ([769bae7](https://github.com/cosmicspork/tracon/commit/769bae705f7eb39f6d319bf4bbb5ecf431deabab))
* provenance-verified releases and paginated forge listings ([#157](https://github.com/cosmicspork/tracon/issues/157)) ([0f3bf6c](https://github.com/cosmicspork/tracon/commit/0f3bf6ca5d24674ddd28217bb7c4c38c87e9e37b))
* **review:** an external harness submits its own worktree for review ([8a1cc42](https://github.com/cosmicspork/tracon/commit/8a1cc4245096a3ac908b9944413b35e27549bbca))
* **review:** an external harness submits its own worktree for review ([b9f9b4d](https://github.com/cosmicspork/tracon/commit/b9f9b4da2c0926e6077a3f79b07aaeab3da9a71c))
* runtime-owned workspaces without host bind mounts ([#158](https://github.com/cosmicspork/tracon/issues/158)) ([f02995d](https://github.com/cosmicspork/tracon/commit/f02995d80bb5047c9d1fc0f2fdae793fc7067eb0))
* scoped authority grants for consequential actions ([#156](https://github.com/cosmicspork/tracon/issues/156)) ([88a6c72](https://github.com/cosmicspork/tracon/commit/88a6c7221cf70e3cc6cb04da637488249a0542a4))
* **service:** the unit runs the binary that installed it; the node starts the podman machine ([fc2c579](https://github.com/cosmicspork/tracon/commit/fc2c579a14a808bfc61cff5f9755a24df784fe8b))
* **service:** the unit runs the binary that installed it; the node starts the podman machine ([db637cb](https://github.com/cosmicspork/tracon/commit/db637cbd76b05757bb15b74399c1c8f40db42540))
* **tools:** consulta profiles within a channel ([a7f707e](https://github.com/cosmicspork/tracon/commit/a7f707eb361798f8978436b1317fa85442022139))
* **tools:** consulta profiles within a channel ([bbe7e74](https://github.com/cosmicspork/tracon/commit/bbe7e741e0e15abb38ad83d3fb4a1ec608d66cb7))
* **tools:** github pr_status, pr_comment, run_status ([829b9cf](https://github.com/cosmicspork/tracon/commit/829b9cfec5edd4e9623e79cb2dd0946f23cd3d59))
* **tools:** github pr_status, pr_comment, run_status ([7f43ff9](https://github.com/cosmicspork/tracon/commit/7f43ff92ad01c1a3c0e8273a2c50c39cd455d036))
* **tools:** jira issue search and gitlab pipelines ([7660a03](https://github.com/cosmicspork/tracon/commit/7660a03bc489e4a9bad32a125eecb06fb9ae5439))
* **tools:** jira issue search and gitlab pipelines ([115f9ab](https://github.com/cosmicspork/tracon/commit/115f9abfabbfc6261d153807404b43e0d39ecce0))


### Bug Fixes

* **ci:** release test database lock before await ([23e495b](https://github.com/cosmicspork/tracon/commit/23e495b82bd7fe31c0f5cd81a1dcf7e5f98fda51))
* **gateway:** shape Anthropic subscription requests as the token demands ([#166](https://github.com/cosmicspork/tracon/issues/166)) ([cab972b](https://github.com/cosmicspork/tracon/commit/cab972bd818cf8d9ea129b4a108706327cdaaade))
* **omp:** list Codex models under openai-codex in the probed catalogue ([#174](https://github.com/cosmicspork/tracon/issues/174)) ([21b42c3](https://github.com/cosmicspork/tracon/commit/21b42c3dcdcc3b61bd0c0ba3eb13f27fc45dd2e9))
* **omp:** pass the servable predicate in the harness wiring tests ([#175](https://github.com/cosmicspork/tracon/issues/175)) ([267f048](https://github.com/cosmicspork/tracon/commit/267f048ba529112b54307bca88508fb6785dc0c2))
* **omp:** pin models.yml so a probe's token cannot shadow a session's ([#165](https://github.com/cosmicspork/tracon/issues/165)) ([3531835](https://github.com/cosmicspork/tracon/commit/3531835b87fc382e162d4f67dc5a6be7a0935837))
* **omp:** surface provider errors during a turn and skip unbound local probes ([#173](https://github.com/cosmicspork/tracon/issues/173)) ([e7fe7fc](https://github.com/cosmicspork/tracon/commit/e7fe7fc6a7f818f22a98da783b427442cd7b7da0))
* **review:** cap review_status wait below the MCP client timeout ([#172](https://github.com/cosmicspork/tracon/issues/172)) ([ff3b864](https://github.com/cosmicspork/tracon/commit/ff3b8641f6b03b8fe6e19720132b4b0e2e87186f))
* **review:** persist and return the check command in check_run evidence ([#171](https://github.com/cosmicspork/tracon/issues/171)) ([facf126](https://github.com/cosmicspork/tracon/commit/facf126c1c08d9d0789eca71e1f2f836d9f9b1ea))

## [0.14.0](https://github.com/cosmicspork/tracon/compare/v0.13.1...v0.14.0) (2026-09-09)


### Features

* **channels:** a default channel, per node and per browser ([169f8dc](https://github.com/cosmicspork/tracon/commit/169f8dcb9bf51ad88bb2294ba4ed365fbed0c0cf))
* **channels:** a default channel, per node and per browser ([61416d6](https://github.com/cosmicspork/tracon/commit/61416d667650ef9a1d18a0428e7130e0e131e3f0))
* **channels:** delete an archived channel from this node ([7a4a0f4](https://github.com/cosmicspork/tracon/commit/7a4a0f45bd5b4a09398d550055c34cb9f6c6d8c7))
* **channels:** delete an archived channel from this node ([c6bc1ca](https://github.com/cosmicspork/tracon/commit/c6bc1ca532271f22b9927c2f4995aba614282b0d))
* **mesh:** the hub as a card, and a way to unpair ([14a5b4c](https://github.com/cosmicspork/tracon/commit/14a5b4c2fadbbd40d759dab9e9234da1870aed4f))
* **mesh:** the hub as a card, and a way to unpair ([6fd8e8c](https://github.com/cosmicspork/tracon/commit/6fd8e8c77a4e866fc9bc81ab383f806cdf200fd4))
* **spa:** search boxes for repositories and models, a budget that reads ([710b9d0](https://github.com/cosmicspork/tracon/commit/710b9d02ee72ba93d7367b49c7681251bff7747d))
* **spa:** search boxes for repositories and models, a budget that reads ([a8a599d](https://github.com/cosmicspork/tracon/commit/a8a599d12e83cc45972880cffe182a15ead85a52))
* **wrapper:** keep the node running through an app update ([12f8272](https://github.com/cosmicspork/tracon/commit/12f82726ed6cc9d8ebe01bd6c4df0086077a0410))
* **wrapper:** keep the node running through an app update ([5e8e52d](https://github.com/cosmicspork/tracon/commit/5e8e52d27cdffe13c46c824101998d00ee859466))


### Bug Fixes

* **forge:** clone GitLab projects under their group path, say when a token is rejected ([d30c560](https://github.com/cosmicspork/tracon/commit/d30c56081ef80ed6dd340c9773df2ba0eec99773))
* **forge:** clone GitLab projects under their group path, say when a token is rejected ([602b34c](https://github.com/cosmicspork/tracon/commit/602b34ccf9f4e6e1de5a1a9e4a861b793c9bbac9))
* **spa:** keep the loopback flag across node frames, fold node cards, trim the text ([06655dd](https://github.com/cosmicspork/tracon/commit/06655dd492ed2782b4ecfc97becd0ebb0aa717c4))
* **spa:** keep the loopback flag across node frames, fold node cards, trim the text ([f836827](https://github.com/cosmicspork/tracon/commit/f8368274586510f65f7a71e2b3edd2776107e6fc))

## [0.13.1](https://github.com/cosmicspork/tracon/compare/v0.13.0...v0.13.1) (2026-09-08)


### Bug Fixes

* **node:** an attached harness's card reaches an interface already open ([#125](https://github.com/cosmicspork/tracon/issues/125)) ([83e1598](https://github.com/cosmicspork/tracon/commit/83e159815ad72e7e60e51258f1588260cca54985))
* **wrapper:** a check that never answers must not disable the update button ([#124](https://github.com/cosmicspork/tracon/issues/124)) ([625ce90](https://github.com/cosmicspork/tracon/commit/625ce90fd03d496e18dbcf1372bd79f5cc857ed1))

## [0.13.0](https://github.com/cosmicspork/tracon/compare/v0.12.2...v0.13.0) (2026-09-08)


### Features

* **node:** a harness you run yourself, using this node's tools ([a5728c3](https://github.com/cosmicspork/tracon/commit/a5728c33dddae1d6c58719efea25246606aa41bc))


### Bug Fixes

* **mesh:** read the enrolment backlog without a poll interval per page ([#121](https://github.com/cosmicspork/tracon/issues/121)) ([e744f65](https://github.com/cosmicspork/tracon/commit/e744f6520801baeddbc2b3837d120d8501a40c7a))
* **spa:** keep the snapshots that answered when one endpoint fails ([#122](https://github.com/cosmicspork/tracon/issues/122)) ([a8872f8](https://github.com/cosmicspork/tracon/commit/a8872f892883129ededeedfab4a629ae8363f24f))

## [0.12.2](https://github.com/cosmicspork/tracon/compare/v0.12.1...v0.12.2) (2026-09-03)


### Bug Fixes

* **node:** compile remote device login ([d2bbfde](https://github.com/cosmicspork/tracon/commit/d2bbfde163854aa31985c6b5ce2d5b22d4ba51af))
* **node:** use device login remotely ([9fd9da4](https://github.com/cosmicspork/tracon/commit/9fd9da42b2ad27df8a694135210986be9ef35db9))
* **node:** use device login remotely ([15c5ad2](https://github.com/cosmicspork/tracon/commit/15c5ad2b09c3bd225f7cab0dc2b5df5d7b96bab7))
* **spa:** defer provider sign-in window ([9c31a05](https://github.com/cosmicspork/tracon/commit/9c31a0563de87dfd2f5625345da1fa0d06e4deac))
* **spa:** defer provider sign-in window ([960ce0d](https://github.com/cosmicspork/tracon/commit/960ce0d16cfdee7558300c811eb68b18faaae313))

## [0.12.1](https://github.com/cosmicspork/tracon/compare/v0.12.0...v0.12.1) (2026-09-03)


### Bug Fixes

* **spa:** preserve provider popup navigation in PWAs ([f568a12](https://github.com/cosmicspork/tracon/commit/f568a126ca91371e674f1ad644cd63bc30560609))
* **spa:** preserve provider popup navigation in PWAs ([e446a2c](https://github.com/cosmicspork/tracon/commit/e446a2c30ad1e78b0598c295dad02deacbd23129))

## [0.12.0](https://github.com/cosmicspork/tracon/compare/v0.11.0...v0.12.0) (2026-09-03)


### Features

* make connection setup work from the GUI ([#112](https://github.com/cosmicspork/tracon/issues/112)) ([65253f3](https://github.com/cosmicspork/tracon/commit/65253f33eb95329e4137ed191dacd905cbfc140e))

## [0.11.0](https://github.com/cosmicspork/tracon/compare/v0.10.0...v0.11.0) (2026-09-02)


### Features

* a channel binds a model to each phase ([#106](https://github.com/cosmicspork/tracon/issues/106)) ([c3fe562](https://github.com/cosmicspork/tracon/commit/c3fe562c99746749598a39bb147f65a0dc46e73b))
* one home, and work starts by typing what needs doing ([#107](https://github.com/cosmicspork/tracon/issues/107)) ([a9af969](https://github.com/cosmicspork/tracon/commit/a9af9695d5cd0b08eaace14c3887e13447d35b00))
* put sessions and channels away without losing them ([#108](https://github.com/cosmicspork/tracon/issues/108)) ([7c92da6](https://github.com/cosmicspork/tracon/commit/7c92da657a99abf42813c830326a96ab63d39db9))
* **spa:** a hub you can pair, from the words that said you had none ([#109](https://github.com/cosmicspork/tracon/issues/109)) ([2c3e3a4](https://github.com/cosmicspork/tracon/commit/2c3e3a4a9443606773ffa7aef21e9121149d723d))
* **wrapper:** add macOS self-update ([#103](https://github.com/cosmicspork/tracon/issues/103)) ([b2b0931](https://github.com/cosmicspork/tracon/commit/b2b09317f3d21d134eb9a32a84430579bbdb7b40))


### Bug Fixes

* **node:** write the identity seed atomically ([#111](https://github.com/cosmicspork/tracon/issues/111)) ([1843a6c](https://github.com/cosmicspork/tracon/commit/1843a6c8c325176c38b65cbe34558a9b1dda9463))
* **spa:** the channel a node actually has, repos by name, errors in words ([#105](https://github.com/cosmicspork/tracon/issues/105)) ([3205d41](https://github.com/cosmicspork/tracon/commit/3205d418ac48d2c0b5a525c7a15a16618480578d))

## [0.10.0](https://github.com/cosmicspork/tracon/compare/v0.9.1...v0.10.0) (2026-09-01)


### Features

* **wrapper:** add AppImage self-update ([#101](https://github.com/cosmicspork/tracon/issues/101)) ([6ea02d4](https://github.com/cosmicspork/tracon/commit/6ea02d4bf07493d721ddaadba6f1ed91c892e853))

## [0.9.1](https://github.com/cosmicspork/tracon/compare/v0.9.0...v0.9.1) (2026-09-01)


### Bug Fixes

* **wrapper:** a menu-only tray icon, a ⌘Q that listens, and one instance ([#99](https://github.com/cosmicspork/tracon/issues/99)) ([79da7f6](https://github.com/cosmicspork/tracon/commit/79da7f6930d896ebf2ea53b3de91767059c6b875))

## [0.9.0](https://github.com/cosmicspork/tracon/compare/v0.8.0...v0.9.0) (2026-08-31)


### Features

* **wrapper:** open the window at launch, and say what ⌘Q and the dock do ([#97](https://github.com/cosmicspork/tracon/issues/97)) ([34e6142](https://github.com/cosmicspork/tracon/commit/34e61427a2ba51fc928e328b0976aaa3361b6952))


### Bug Fixes

* **spa:** keep the rail's footer at the bottom of the rail ([#96](https://github.com/cosmicspork/tracon/issues/96)) ([3d0c047](https://github.com/cosmicspork/tracon/commit/3d0c047161fe30a69df79d26c48a460f5befa673))

## [0.8.0](https://github.com/cosmicspork/tracon/compare/v0.7.0...v0.8.0) (2026-08-31)


### Features

* a settings pane, so a node is stood up without a shell on it ([#94](https://github.com/cosmicspork/tracon/issues/94)) ([b29e15f](https://github.com/cosmicspork/tracon/commit/b29e15fda70e8047fd353c18a9fd9978fe134c6f))


### Bug Fixes

* resolve the podman binary without a login-shell PATH ([#90](https://github.com/cosmicspork/tracon/issues/90)) ([0a1424c](https://github.com/cosmicspork/tracon/commit/0a1424c35efd24c37d62503332f6cea2055f438e))
* **spa:** coarser ages, honest session rows, an unclipped rail ([#93](https://github.com/cosmicspork/tracon/issues/93)) ([d7a6878](https://github.com/cosmicspork/tracon/commit/d7a687853ee84d9b6ac21d5c9f5ca3f3556e3874))
* **wrapper:** one template tray icon, and a dock icon that opens the window ([#91](https://github.com/cosmicspork/tracon/issues/91)) ([393a387](https://github.com/cosmicspork/tracon/commit/393a38738132de1c172dadd81f8c36aa3ddf5729))

## [0.7.0](https://github.com/cosmicspork/tracon/compare/v0.6.0...v0.7.0) (2026-08-31)


### ⚠ BREAKING CHANGES

* CONTRACT_VERSION 2 -> 3. A node on this release drops frames from, and has its frames dropped by, any peer still on 0.6.0; the hub and every node must be upgraded together.

### Features

* anywhere operations — phone-first provisioning, forge repos, and mesh provider control ([#87](https://github.com/cosmicspork/tracon/issues/87)) ([72c28f3](https://github.com/cosmicspork/tracon/commit/72c28f37f1f8f2efa764151088e2783addabfaf6))

## [0.6.0](https://github.com/cosmicspork/tracon/compare/v0.5.0...v0.6.0) (2026-08-29)


### Features

* **adapter:** drive Claude Code over its stream-json control protocol ([#74](https://github.com/cosmicspork/tracon/issues/74)) ([fbeb4d8](https://github.com/cosmicspork/tracon/commit/fbeb4d896f15f76c705e177399eec36f6d8ab59b))
* **corpus:** fuse the vector index into recall ([#75](https://github.com/cosmicspork/tracon/issues/75)) ([4fa9c67](https://github.com/cosmicspork/tracon/commit/4fa9c6792c6f979f8e003bd5d59892428a6683b5))
* embeddings and a vector index beside FTS5 ([#71](https://github.com/cosmicspork/tracon/issues/71)) ([f11ce87](https://github.com/cosmicspork/tracon/commit/f11ce872e3697f309cae84b2f43115c03cf6b9f8))
* **embed:** let the embedding endpoint want an API key ([#77](https://github.com/cosmicspork/tracon/issues/77)) ([816339e](https://github.com/cosmicspork/tracon/commit/816339e85580f127023778c603fce3db76851b29))
* **notify:** push to the phone from the node itself, no bridge in between ([#82](https://github.com/cosmicspork/tracon/issues/82)) ([f774511](https://github.com/cosmicspork/tracon/commit/f7745117ace87f8550b84e1e71ee29a088a74f04))
* **wrapper:** let the app run the node it talks to ([#78](https://github.com/cosmicspork/tracon/issues/78)) ([58cbda8](https://github.com/cosmicspork/tracon/commit/58cbda827607910705ce0122f29bd542e7a25828))


### Bug Fixes

* **config:** stop the test suite writing the operator's state directory ([#79](https://github.com/cosmicspork/tracon/issues/79)) ([9fd19b1](https://github.com/cosmicspork/tracon/commit/9fd19b1ab5a76e4208e823ed0cbb2a0e58fde9f5))
* **spa:** stop the patch fuzz test spawning a repo per round ([#72](https://github.com/cosmicspork/tracon/issues/72)) ([48d55ef](https://github.com/cosmicspork/tracon/commit/48d55ef21394a7574d92a33c95f731b3f3bf3c2a))

## [0.5.0](https://github.com/cosmicspork/tracon/compare/v0.4.0...v0.5.0) (2026-08-28)


### Features

* edit a reviewed diff and send it back as a patch ([#66](https://github.com/cosmicspork/tracon/issues/66)) ([7b405f0](https://github.com/cosmicspork/tracon/commit/7b405f010c189221859d8df2682fcb82fe2382a4))
* **node:** install the node under systemd or launchd ([#67](https://github.com/cosmicspork/tracon/issues/67)) ([b1f2658](https://github.com/cosmicspork/tracon/commit/b1f2658534448c29758f9dd9c7eb996f57eed12f))
* **node:** operator token and cookie auth for off-machine clients ([#62](https://github.com/cosmicspork/tracon/issues/62)) ([1a2cc01](https://github.com/cosmicspork/tracon/commit/1a2cc01c5a27ffe7b1626d7063f3057266e44943))
* **node:** push what waits on the operator to a channel's sink ([#64](https://github.com/cosmicspork/tracon/issues/64)) ([62b5327](https://github.com/cosmicspork/tracon/commit/62b53279d79b105247e1581d078fc686546c22ec))
* **spa:** make the interface installable ([#65](https://github.com/cosmicspork/tracon/issues/65)) ([4efe664](https://github.com/cosmicspork/tracon/commit/4efe6644f5b68abf155ef31006f15435398a198a))
* **wrapper:** a Tauri tray client for a running node ([#68](https://github.com/cosmicspork/tracon/issues/68)) ([3e50d79](https://github.com/cosmicspork/tracon/commit/3e50d794fba62a460aae357d8452a7aa6ed194c2))

## [0.4.0](https://github.com/cosmicspork/tracon/compare/v0.3.0...v0.4.0) (2026-08-28)


### Features

* **metrics:** per-channel daily ceiling, metrics rollups, provenance per commit, and channel bindings ([#59](https://github.com/cosmicspork/tracon/issues/59)) ([30a4b73](https://github.com/cosmicspork/tracon/commit/30a4b735c66917d1b7998e38bc0da94bd71fa23a))
* **review:** deterministic checks at submit, a diff cap, and a fresh review session whose verdict lands on the card ([#58](https://github.com/cosmicspork/tracon/issues/58)) ([954678d](https://github.com/cosmicspork/tracon/commit/954678dc7bdb4cf3dd553cb5188dd0d805c70e55))
* **session:** phases with a required ready item, plan artifact gate, and policy version on the row ([#57](https://github.com/cosmicspork/tracon/issues/57)) ([5a6f3d6](https://github.com/cosmicspork/tracon/commit/5a6f3d6d19eb6ef0805e629bb5649e65787225df))
* **spa:** Work screen and item view, the ready-work picker, checks and phases on sessions, review verdicts, channel meters, metrics ([#60](https://github.com/cosmicspork/tracon/issues/60)) ([0cec701](https://github.com/cosmicspork/tracon/commit/0cec701acc7ab567e0be9ec4728875bba8c41760))
* **sync:** work_item table, hash ids, and the deterministic ready-work order ([#55](https://github.com/cosmicspork/tracon/issues/55)) ([09a149c](https://github.com/cosmicspork/tracon/commit/09a149c76b60448c85ec67368900593557662f77))
* **work:** the ledger on the node: store, API, CLI, agent tools, and item close ends the session ([#56](https://github.com/cosmicspork/tracon/issues/56)) ([d7fcc15](https://github.com/cosmicspork/tracon/commit/d7fcc1597d64fd67104efd587225512aeb86ad67))


### Bug Fixes

* harden document and mesh trust boundaries ([#52](https://github.com/cosmicspork/tracon/issues/52)) ([19eb2ad](https://github.com/cosmicspork/tracon/commit/19eb2ad242b2ebe6e49c3c30a3a86e66eaaaa047))

## [0.3.0](https://github.com/cosmicspork/tracon/compare/v0.2.2...v0.3.0) (2026-08-28)


### Features

* **broker:** seal the credential store and hand credentials off over the mesh ([#37](https://github.com/cosmicspork/tracon/issues/37)) ([38c86c8](https://github.com/cosmicspork/tracon/commit/38c86c847b26cd075b8f05b20f646dec0b82b8dd))
* **corpus:** memory and document tools, bundle v3, corpus API and CLI ([#44](https://github.com/cosmicspork/tracon/issues/44)) ([92d3fc6](https://github.com/cosmicspork/tracon/commit/92d3fc6ee646abb8a902bd7c3775ea08894e42eb))
* **corpus:** per-session orientation from the corpus, the node, and the policy ([#45](https://github.com/cosmicspork/tracon/issues/45)) ([77ed9c5](https://github.com/cosmicspork/tracon/commit/77ed9c5e6d62ffa81e23d7c6475dccb6cb9fb223))
* **corpus:** replicated documents and memory, recall, project identity, mesh sync ([#43](https://github.com/cosmicspork/tracon/issues/43)) ([16ceccf](https://github.com/cosmicspork/tracon/commit/16ceccf6f4d97d43ada0d7387a74e570a81e6d4c))
* **gateway:** broker model credentials through a node-owned gateway ([#39](https://github.com/cosmicspork/tracon/issues/39)) ([6f47c4e](https://github.com/cosmicspork/tracon/commit/6f47c4ef23cb7a5cbe71624ca3677ce628d3a665))
* **hub:** encrypted snapshots to object storage, and restore ([#48](https://github.com/cosmicspork/tracon/issues/48)) ([39a910c](https://github.com/cosmicspork/tracon/commit/39a910cc155a0f58719dadddd9ccddd1ec587c69))
* **hub:** the hub as a replica for channels it is handed ([#46](https://github.com/cosmicspork/tracon/issues/46)) ([82037b1](https://github.com/cosmicspork/tracon/commit/82037b19ded793be13632ebb3ad19602b471fa9f))
* **memory:** nightly promotion batches through the approval queue ([#47](https://github.com/cosmicspork/tracon/issues/47)) ([a0fe86e](https://github.com/cosmicspork/tracon/commit/a0fe86e05f9472c2aa643de30de557a5428ac40c))
* **proto:** record changesets and contract version 2 ([#41](https://github.com/cosmicspork/tracon/issues/41)) ([036309f](https://github.com/cosmicspork/tracon/commit/036309f2dde7a0bc5cd70f2046d68adb4d3731f8))
* **providers:** connect a model provider through the harness's own login ([#40](https://github.com/cosmicspork/tracon/issues/40)) ([55e96ac](https://github.com/cosmicspork/tracon/commit/55e96acf0fa070f5480fef0850dedef986650f9b))
* **spa:** documents screen with search, markdown view, and a conflict-aware editor ([#49](https://github.com/cosmicspork/tracon/issues/49)) ([62e00b1](https://github.com/cosmicspork/tracon/commit/62e00b1e3255791bed15c56daa22bc68506cb2d9))
* **sync:** shared record schema, HLC, and last-writer-wins changesets ([#42](https://github.com/cosmicspork/tracon/issues/42)) ([ce74f49](https://github.com/cosmicspork/tracon/commit/ce74f49e3887ee8dfefa8df6bb9f330dec2ccc81))

## [0.2.2](https://github.com/cosmicspork/tracon/compare/v0.2.1...v0.2.2) (2026-08-28)


### Bug Fixes

* **mesh:** tell the hub which channels this node holds before granting them ([f2cd842](https://github.com/cosmicspork/tracon/commit/f2cd842bc8f7b779b84acdd709bfbed8d874377a))
* **mesh:** tell the hub which channels this node holds before granting them ([acd22ad](https://github.com/cosmicspork/tracon/commit/acd22ad3fef594cd842b5e0f3dbd32d22a8e024e))

## [0.2.1](https://github.com/cosmicspork/tracon/compare/v0.2.0...v0.2.1) (2026-08-28)


### Bug Fixes

* **deploy:** grant get on pods/attach — the websocket attach is a GET ([a0f0de3](https://github.com/cosmicspork/tracon/commit/a0f0de35ce713472fc57d631983da9fc6ca2ddd6))
* **node:** pin the gated probe pod by hostname label, not nodeName ([54ca9c0](https://github.com/cosmicspork/tracon/commit/54ca9c05f17c330491b3238884ff683cd8f0d6f4))
* **node:** pin the gated probe pod by hostname label, not nodeName ([ae5c08d](https://github.com/cosmicspork/tracon/commit/ae5c08ded32d2d9b807c0882ad18f9cbde1479a9))
* **node:** pin the gated probe pod by hostname label, not nodeName ([8fb31db](https://github.com/cosmicspork/tracon/commit/8fb31db2dd7521c035efbb0a259aded886910f17))

## [0.2.0](https://github.com/cosmicspork/tracon/compare/v0.1.0...v0.2.0) (2026-08-28)


### Features

* **broker:** gitlab and jira as narrow brokered tools ([2f8cce7](https://github.com/cosmicspork/tracon/commit/2f8cce7894388b11d8ff665416198f8e8b1070ae))
* **broker:** gitlab and jira as narrow brokered tools ([a1e0591](https://github.com/cosmicspork/tracon/commit/a1e0591e7d141bc10b88c90d271b1b53e9d39a60))
* **broker:** node bindings and policy on every brokered tool call ([20760bc](https://github.com/cosmicspork/tracon/commit/20760bc49c5572b1d5ae2fdcec2011cbebad64cd))
* **broker:** node bindings and policy on every brokered tool call ([ae88722](https://github.com/cosmicspork/tracon/commit/ae88722403d4b91313e2a527cd2ac6baf6469c48))
* credential broker and the node's first brokered tool ([d791a1d](https://github.com/cosmicspork/tracon/commit/d791a1d9151989c53a0fc111aeb25c3fa6d8f129))
* credential broker and the node's first brokered tool ([24a5aa6](https://github.com/cosmicspork/tracon/commit/24a5aa67b5a78e6c800364cb7e1ac919834ed42a))
* **enroll:** invitations, key and policy handoff, hot-reloaded policy ([97c879f](https://github.com/cosmicspork/tracon/commit/97c879fc5ac0677c540f02b4cfa9b146e24c8513))
* **enroll:** invitations, key and policy handoff, hot-reloaded policy ([9750170](https://github.com/cosmicspork/tracon/commit/97501702d98e4a18502a70fed61d4da777711e47))
* **hub:** relay crate, image, and release pipeline ([5864b2d](https://github.com/cosmicspork/tracon/commit/5864b2d47cb46e13015b0d02345299980a1366ef))
* **hub:** relay crate, image, and release pipeline ([293a189](https://github.com/cosmicspork/tracon/commit/293a18946e801b12702b5c2ed9611fd9ed37875a))
* **mesh:** forward commands to session owners and mesh-aware interface ([fb36ec2](https://github.com/cosmicspork/tracon/commit/fb36ec27d2dc2a0b8aba3f891a15e892c95e40e9))
* **mesh:** forward commands to session owners and mesh-aware interface ([ab04cbd](https://github.com/cosmicspork/tracon/commit/ab04cbd2abe0ea25270d439a610d44b41acc0bef))
* **mesh:** hub client with outbox, cursor pull, mirroring, and presence ([1ad7f0b](https://github.com/cosmicspork/tracon/commit/1ad7f0b3205f13cd690882d2343a331094447575))
* **mesh:** hub client with outbox, cursor pull, mirroring, and presence ([8fb1ec4](https://github.com/cosmicspork/tracon/commit/8fb1ec4bbb8b48170a32ad09716818abd3f4f0f8))
* **node:** kubernetes runtime backend ([0e6dc7f](https://github.com/cosmicspork/tracon/commit/0e6dc7f9032b54932ed0f9c7eb005a93da9cbd28))
* **node:** kubernetes runtime backend — harness pods, attach, connect proxy, checks ([ffe2afc](https://github.com/cosmicspork/tracon/commit/ffe2afcfa022658e6763ecb120241a3ec5a3eb2d))
* **node:** node-owned harness volume, Linux socket forward, embedded images, install.sh ([c4428c8](https://github.com/cosmicspork/tracon/commit/c4428c809f78c2a377be4e3a19eb07f06843122d))
* **node:** node-owned harness volume, Linux socket forward, embedded images, install.sh ([ba53719](https://github.com/cosmicspork/tracon/commit/ba53719d2787a319a39eaee224bd630728202cac))
* podman runner and boundary checks ([29937e7](https://github.com/cosmicspork/tracon/commit/29937e76d9aae2c9bc2622296e027586f48e8c8f))
* policy, and the five working agreements as rules ([90d2b91](https://github.com/cosmicspork/tracon/commit/90d2b919f3d65ce3c4fdb36dcb83caf816ad234e))
* policy, and the five working agreements as rules ([29fb80d](https://github.com/cosmicspork/tracon/commit/29fb80d66814296bbc564a293a964231626c875a))
* **proto:** mesh wire contract crate ([85b5bf5](https://github.com/cosmicspork/tracon/commit/85b5bf51b9be699e7654f8596384a1f486c03e78))
* **proto:** mesh wire contract crate with pinned vectors ([9c5699e](https://github.com/cosmicspork/tracon/commit/9c5699e03afe8e5242e7bac26c244d46401c59f2))
* review before publish, enforced ([cc5eb81](https://github.com/cosmicspork/tracon/commit/cc5eb811543460c4f06a1ff613a466c81e04398e))
* review before publish, enforced ([de46459](https://github.com/cosmicspork/tracon/commit/de464597954e6187d0989bef7c16779347e44d41))
* sessions, permissions, budget, and the event stream ([dd4501b](https://github.com/cosmicspork/tracon/commit/dd4501b7b2f62c1ab3c283b29166443660a474f4))
* store, acp codec, and omp adapter ([0b6d870](https://github.com/cosmicspork/tracon/commit/0b6d8703ad14bbe21b61855a7ecdedc5e651adae))
* the interface, and honest restarts ([20a64ad](https://github.com/cosmicspork/tracon/commit/20a64ad8c0e9493ad525a11dcd8b34ea1675b310))
* the interface, and honest restarts ([58cbb15](https://github.com/cosmicspork/tracon/commit/58cbb15717f6b2ee749e25ab6eeacb1408a77473))
* the phone side, and a design record that matches what was built ([adb261d](https://github.com/cosmicspork/tracon/commit/adb261d03c233f7a495cd346df162dde23eebfa9))
* the phone side, and a design record that matches what was built ([03bafaa](https://github.com/cosmicspork/tracon/commit/03bafaaea2d8cab234aecdd8730dea8d0ccfa4c3))
* tool surface reduction, request-changes, and static musl builds ([db6edd5](https://github.com/cosmicspork/tracon/commit/db6edd50084a1a4779e6b266b3337496a083d065))
* tool surface reduction, request-changes, and static musl builds ([36bbc24](https://github.com/cosmicspork/tracon/commit/36bbc245d5129e0eb6158bede1889bc4fc2cb3d8))


### Bug Fixes

* **boundary:** stop the harness reaching what the node holds ([dea0cd9](https://github.com/cosmicspork/tracon/commit/dea0cd91f742093e453960c3b84bc7e4fc8ff003))
* **gate:** tighten policy, the SQL guard, and credential handling ([96c4f4e](https://github.com/cosmicspork/tracon/commit/96c4f4ed04ed31d7cb2e66ed343ff1d9ef54eae4))
* **review:** make approve atomic and honest ([4add16e](https://github.com/cosmicspork/tracon/commit/4add16e593dd197653570e4272c0acaef731da7d))
* select tracon binary in just recipes ([301afbf](https://github.com/cosmicspork/tracon/commit/301afbff54d9c0d6f9eca3b3d3d90a2cf00f0f16))
* **session:** fail closed, clean up, and do not deadlock or stall ([d4cf7ae](https://github.com/cosmicspork/tracon/commit/d4cf7aef5090716335b02075aab7ac1bd2e00db7))
* **spa:** classify diffs by hunk, deliver node frames, fix races ([f780b34](https://github.com/cosmicspork/tracon/commit/f780b34db0f10cb429cb519d07bb69df92380a1a))
