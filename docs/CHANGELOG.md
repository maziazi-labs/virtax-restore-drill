# Changelog

## [0.6.1](https://github.com/maziazi-labs/virtax-restore-drill/compare/v0.6.0...v0.6.1) (2027-01-02)


### Bug Fixes

* **virtax:** handle 0.1.30 memory errors, rules 16 and dm-flakey setup ([#80](https://github.com/maziazi-labs/virtax-restore-drill/issues/80)) ([b98d988](https://github.com/maziazi-labs/virtax-restore-drill/commit/b98d9884552361a64f4f7569ce34d08e795a20b5))

## [0.6.0](https://github.com/maziazi-labs/virtax-restore-drill/compare/v0.5.0...v0.6.0) (2026-12-31)


### Features

* **check:** check one point of your own ([#68](https://github.com/maziazi-labs/virtax-restore-drill/issues/68)) ([d22ec71](https://github.com/maziazi-labs/virtax-restore-drill/commit/d22ec71864c1e1e10ba7413bc5c113808e89ef55))

## [0.5.0](https://github.com/maziazi-labs/virtax-restore-drill/compare/v0.4.1...v0.5.0) (2026-12-30)


### Features

* **core:** extend cluster contract for fault mode ([#73](https://github.com/maziazi-labs/virtax-restore-drill/issues/73)) ([b134540](https://github.com/maziazi-labs/virtax-restore-drill/commit/b134540ed5b9758bc4f79c0cad33ab6ae99c832c))
* **faults:** replay with a storage crash ([#76](https://github.com/maziazi-labs/virtax-restore-drill/issues/76)) ([7f3e45c](https://github.com/maziazi-labs/virtax-restore-drill/commit/7f3e45c15f1868448302ab262a049e8eedb586db))

## [0.4.1](https://github.com/maziazi-labs/virtax-restore-drill/compare/v0.4.0...v0.4.1) (2026-12-30)


### Bug Fixes

* **faults:** write lost-write probe results under repo root results/ ([#69](https://github.com/maziazi-labs/virtax-restore-drill/issues/69)) ([7b47082](https://github.com/maziazi-labs/virtax-restore-drill/commit/7b47082e1587bbca74d5006533eb92a200f26d21))

## [0.4.0](https://github.com/maziazi-labs/virtax-restore-drill/compare/v0.3.0...v0.4.0) (2026-12-28)


### Features

* **demo:** show a dead point with one command ([#59](https://github.com/maziazi-labs/virtax-restore-drill/issues/59)) ([2d615e7](https://github.com/maziazi-labs/virtax-restore-drill/commit/2d615e75b0712f45f37c12b8ebd87a28857f7e09))

## [0.3.0](https://github.com/maziazi-labs/virtax-restore-drill/compare/v0.2.0...v0.3.0) (2026-12-28)


### Features

* **cli:** add up the shards and judge the sweep ([#52](https://github.com/maziazi-labs/virtax-restore-drill/issues/52)) ([3396335](https://github.com/maziazi-labs/virtax-restore-drill/commit/33963351ca83799caac25e03c3f86118bb9cded8))
* **cli:** run a hunt and keep its report ([#51](https://github.com/maziazi-labs/virtax-restore-drill/issues/51)) ([27b25dd](https://github.com/maziazi-labs/virtax-restore-drill/commit/27b25dd8f1ddf132b7cf3acaefa7d6bc886f3d3f))
* **core:** search every sequence and group what fails ([#50](https://github.com/maziazi-labs/virtax-restore-drill/issues/50)) ([c160e1c](https://github.com/maziazi-labs/virtax-restore-drill/commit/c160e1c0b046118741bacd3c72e3585c422d7ba9))
* **core:** shrink a failure and confirm it ([#48](https://github.com/maziazi-labs/virtax-restore-drill/issues/48)) ([c3c76b4](https://github.com/maziazi-labs/virtax-restore-drill/commit/c3c76b4f677c6da9a65cea07d06997ebead42c8c)), refs [#12](https://github.com/maziazi-labs/virtax-restore-drill/issues/12)


### Bug Fixes

* **core:** judge a capture with the writes asked later ([#55](https://github.com/maziazi-labs/virtax-restore-drill/issues/55)) ([4db81fc](https://github.com/maziazi-labs/virtax-restore-drill/commit/4db81fc88025d012c05e4a47ba5a969a007575e7)), refs [#54](https://github.com/maziazi-labs/virtax-restore-drill/issues/54)
* **virtax:** do not retry a machine that cannot be removed on every clean ([#57](https://github.com/maziazi-labs/virtax-restore-drill/issues/57)) ([557b967](https://github.com/maziazi-labs/virtax-restore-drill/commit/557b9676993d87dbbb3cf88620b4deff47a2d882))

## [0.2.0](https://github.com/maziazi-labs/virtax-restore-drill/compare/v0.1.0...v0.2.0) (2026-12-26)


### Features

* **cli:** replay one sequence ([#45](https://github.com/maziazi-labs/virtax-restore-drill/issues/45)) ([7033a11](https://github.com/maziazi-labs/virtax-restore-drill/commit/7033a11c08be41ae824a8470838a7ab000fd4bff))
* **virtax:** call vx with time limits that hold ([#40](https://github.com/maziazi-labs/virtax-restore-drill/issues/40)) ([8610d90](https://github.com/maziazi-labs/virtax-restore-drill/commit/8610d902da43955c2d9eea161cf543aff954b947))
* **virtax:** decide what a failed wake means ([#43](https://github.com/maziazi-labs/virtax-restore-drill/issues/43)) ([393da27](https://github.com/maziazi-labs/virtax-restore-drill/commit/393da27d51cc03f4daf721f8fad9e86dbe2ade40))
* **virtax:** make, change and remove a source machine ([#42](https://github.com/maziazi-labs/virtax-restore-drill/issues/42)) ([3a6503d](https://github.com/maziazi-labs/virtax-restore-drill/commit/3a6503d665c5c502583c402890852344a7862b32))
* **virtax:** start a fork and read its witness ([#44](https://github.com/maziazi-labs/virtax-restore-drill/issues/44)) ([843b6b5](https://github.com/maziazi-labs/virtax-restore-drill/commit/843b6b5211e9762d32e3d2c5ebebc8ffffb39fc6))

## 0.1.0 (2026-12-26)


### Features

* **core:** decide what a fork proves ([#37](https://github.com/maziazi-labs/virtax-restore-drill/issues/37)) ([bcbef36](https://github.com/maziazi-labs/virtax-restore-drill/commit/bcbef36285f7aabea6664f52fde6388cb538bd45))
* **core:** list and shard every valid sequence ([#36](https://github.com/maziazi-labs/virtax-restore-drill/issues/36)) ([e9db0cf](https://github.com/maziazi-labs/virtax-restore-drill/commit/e9db0cf68fac9fca5630219c0b324b909d415005))
* **core:** run one trial on a made-up cluster ([#39](https://github.com/maziazi-labs/virtax-restore-drill/issues/39)) ([22de313](https://github.com/maziazi-labs/virtax-restore-drill/commit/22de313bf3e3a4278491fc6cfe39770ff4c1f983))
* scaffold the drill with contracts, ci and release automation ([#34](https://github.com/maziazi-labs/virtax-restore-drill/issues/34)) ([9665154](https://github.com/maziazi-labs/virtax-restore-drill/commit/966515477dd65120fd3d5440444f81ac25cca65d))
