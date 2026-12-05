# The inputs of the e2e tests beyond the static busybox and the packages of tests/so (cmake/tests.cmake), all under the fixture e2e_fetched. Each is a test
# input that the tests unpack into a guest's root; the comment names the licence where it is not MIT or BSD.
#
# Alpine packages (alpine/v3.24, aarch64): the dynamically linked busybox and xz (examples/node-program/test/dynamic.test.ts) and the language runtimes with the libraries they link
# (examples/node-program/test/runtimes.test.ts and ruby_network.test.ts). A release branch drops a build when a rebuild replaces it: a 404 means the line
# takes the new build and its hash.
set(alpine https://dl-cdn.alpinelinux.org/alpine/v3.24)
armu_fetch(e2e_fetched alpine-busybox-1.37.0-r32.apk ${alpine}/main/aarch64/busybox-1.37.0-r32.apk
  eaeb4010d202044699cf0d58dcf4359bc05091d30cc32f1697daa984a7ec1d00)  # GPL-2.0-only
armu_fetch(e2e_fetched alpine-xz-5.8.5-r0.apk ${alpine}/main/aarch64/xz-5.8.5-r0.apk
  44909d61f10af3eaae8ca70cce2ffe88e97d5abdfe7288bd6767fb46b51c781d)  # GPL-2.0-or-later AND 0BSD AND Public-Domain AND LGPL-2.1-or-later
armu_fetch(e2e_fetched alpine-xz-libs-5.8.5-r0.apk ${alpine}/main/aarch64/xz-libs-5.8.5-r0.apk
  1aeb4822fb375c07d32d35170993a31a1c533b270ee6f408eb0c117b65782476)  # GPL-2.0-or-later AND 0BSD AND Public-Domain AND LGPL-2.1-or-later
armu_fetch(e2e_fetched alpine-perl-5.42.3-r0.apk ${alpine}/main/aarch64/perl-5.42.3-r0.apk
  2e0de796c7ec30c2711816c03bc0af6dc4eee141039387c6530ab21375460f7d)  # Artistic-1.0-Perl OR GPL-1.0-or-later
armu_fetch(e2e_fetched alpine-libbz2-1.0.8-r6.apk ${alpine}/main/aarch64/libbz2-1.0.8-r6.apk
  28cb76bb6d11d2a55c3061b5fcb2ab84996412a248b2c9fe52bb710d0a2a84e7)  # bzip2-1.0.6
armu_fetch(e2e_fetched alpine-zlib-1.4-r0.apk ${alpine}/main/aarch64/zlib-1.4-r0.apk
  d3e30d012a3445222b0b4a28f1d4d97ce67387f8b48561921111696da174f0de)  # Zlib
armu_fetch(e2e_fetched alpine-python3-3.14.10-r2.apk ${alpine}/main/aarch64/python3-3.14.10-r2.apk
  5b3b31cb75a51d0b4956d128f3d737be654740590c0262c4fbd6aae2dfb2afb4)  # PSF-2.0
armu_fetch(e2e_fetched alpine-libssl3-3.5.10-r0.apk ${alpine}/main/aarch64/libssl3-3.5.10-r0.apk
  48f49e5943321632c10d331fe6b27e4e5340df1573f5ee3a42fbe37b63311dc4)  # Apache-2.0
armu_fetch(e2e_fetched alpine-libcrypto3-3.5.10-r0.apk ${alpine}/main/aarch64/libcrypto3-3.5.10-r0.apk
  98038bb712e8e3e9c89e892760c509c4ae2f48a8052d5a5d10973b69c0379ee2)  # Apache-2.0
armu_fetch(e2e_fetched alpine-libexpat-2.11.0-r0.apk ${alpine}/main/aarch64/libexpat-2.11.0-r0.apk
  cf19455af9c5c9dcd3915294d299f743553855519431bba38577b8c4a23c4373)
armu_fetch(e2e_fetched alpine-libffi-3.8.2-r0.apk ${alpine}/main/aarch64/libffi-3.8.2-r0.apk
  231d78957b26072bee17deab6cfc26c6ad3336ab52435f479ad63a2af1e6d1d4)
armu_fetch(e2e_fetched alpine-mpdecimal-4.0.1-r0.apk ${alpine}/main/aarch64/mpdecimal-4.0.1-r0.apk
  358959600f99f58deee30ca9089c7f6f0f1bd73cc0021e321a7dbf6f735935c6)
armu_fetch(e2e_fetched alpine-libncursesw-6.6_p20260516-r0.apk ${alpine}/main/aarch64/libncursesw-6.6_p20260516-r0.apk
  51a7aa4b3ec40b144d0801c0544e0a9f62e2a41d04b6067bb5e95786040741c6)  # X11
armu_fetch(e2e_fetched alpine-ncurses-terminfo-base-6.6_p20260516-r0.apk ${alpine}/main/aarch64/ncurses-terminfo-base-6.6_p20260516-r0.apk
  e0c546b9461bdce206a90bc720cb69aa4628b5a5b8d908c3e5084e00f28f6a9d)  # X11
armu_fetch(e2e_fetched alpine-libpanelw-6.6_p20260516-r0.apk ${alpine}/main/aarch64/libpanelw-6.6_p20260516-r0.apk
  a6912c654c821db4f8a801321709205bd482b0e515b862f2d02045e21b73d97d)  # X11
armu_fetch(e2e_fetched alpine-readline-8.3.3-r1.apk ${alpine}/main/aarch64/readline-8.3.3-r1.apk
  9f0ae0923c02b0d6aba62e9173542b65396ba3f0efefcbf087ea32f1120e7b34)  # GPL-3.0-or-later
armu_fetch(e2e_fetched alpine-sqlite-libs-3.53.4-r0.apk ${alpine}/main/aarch64/sqlite-libs-3.53.4-r0.apk
  b39d8d73c1208838a436f2d481ba605b52a095f8d6ff781556eafc81cd1a13e9)  # blessing
armu_fetch(e2e_fetched alpine-ruby-3.4.13-r0.apk ${alpine}/main/aarch64/ruby-3.4.13-r0.apk
  7c14b09a4464924c70094099f9b537deba87f3dbd2fcb3557ee991462be4fd1b)  # Ruby AND BSD-2-Clause AND MIT
armu_fetch(e2e_fetched alpine-busybox-binsh-1.37.0-r32.apk ${alpine}/main/aarch64/busybox-binsh-1.37.0-r32.apk
  532756e34e7416f67a49a95823a37930657edb122b59c43f4c30488558ad52c5)  # GPL-2.0-only
armu_fetch(e2e_fetched alpine-gmp-6.3.0-r4.apk ${alpine}/main/aarch64/gmp-6.3.0-r4.apk
  4dab6e86b850fe1b5bc0cf2fac17efa4d7f648bea44f3d9019694cc1e1cb12b7)  # LGPL-3.0-or-later OR GPL-2.0-or-later
armu_fetch(e2e_fetched alpine-ruby-libs-3.4.13-r0.apk ${alpine}/main/aarch64/ruby-libs-3.4.13-r0.apk
  6d81774b52cc8b0393c205be43252fdb3ac4270e63310f3af769daf1fc5dfc8c)  # Ruby AND BSD-2-Clause AND MIT
armu_fetch(e2e_fetched alpine-yaml-0.2.5-r2.apk ${alpine}/main/aarch64/yaml-0.2.5-r2.apk
  fb6587c62fbd339d934ca9feb387aa9b3b2003710a1081d8287a4ec49a3d658f)
armu_fetch(e2e_fetched alpine-libucontext-1.5.1-r0.apk ${alpine}/main/aarch64/libucontext-1.5.1-r0.apk
  bb8ff2783ebd1488baebd403b048ea62b8d64f166ea402584f01f1b1a6c89d4f)
armu_fetch(e2e_fetched alpine-lua5.4-5.4.8-r0.apk ${alpine}/main/aarch64/lua5.4-5.4.8-r0.apk
  d7111b38a7b67c32c57cc47018b2628b1957df311a35c4c9e0bdbc7510051143)
armu_fetch(e2e_fetched alpine-lua5.4-libs-5.4.8-r0.apk ${alpine}/main/aarch64/lua5.4-libs-5.4.8-r0.apk
  8c8c3a0bcf83a14068f6c6fe5cd6f05304ba194b561fd93353cf3ba7255024fa)
armu_fetch(e2e_fetched alpine-nodejs-24.22.3-r0.apk ${alpine}/main/aarch64/nodejs-24.22.3-r0.apk
  e5d0dc9749acedadb08ddd48fab57c1c842e0361dc49e7206269bdd2751e29fc)
armu_fetch(e2e_fetched alpine-ada-libs-4.0.0-r0.apk ${alpine}/main/aarch64/ada-libs-4.0.0-r0.apk
  2abf46b79346803a9dbc5dd6de97ddaab907c662805547bff6c6adc76ebb7362)  # ( Apache-2.0 OR MIT ) AND MPL-2.0
armu_fetch(e2e_fetched alpine-brotli-libs-1.2.1-r0.apk ${alpine}/main/aarch64/brotli-libs-1.2.1-r0.apk
  f802b9d5a329c216f02e73607cb8f662c434767e41686367ac0afcf6d0d45d64)
armu_fetch(e2e_fetched alpine-c-ares-1.34.9-r0.apk ${alpine}/main/aarch64/c-ares-1.34.9-r0.apk
  1bda7f36597a3f6d616b0c8bd25cd611299bf353ec5ee2ae102e97694885c2f1)
armu_fetch(e2e_fetched alpine-icu-libs-78.1-r0.apk ${alpine}/main/aarch64/icu-libs-78.1-r0.apk
  2393882dcf1e3f5be98696665c3468dd0d2a85cd568d50abd232729863df9738)  # ICU
armu_fetch(e2e_fetched alpine-icu-data-en-78.1-r0.apk ${alpine}/main/aarch64/icu-data-en-78.1-r0.apk
  3fa1dfb91a081f73c32a46f6ec054196caa37c9fd9569c433ddf6b29415dcf13)  # ICU
armu_fetch(e2e_fetched alpine-nghttp2-libs-1.70.0-r0.apk ${alpine}/main/aarch64/nghttp2-libs-1.70.0-r0.apk
  7ef451f4dcdc065aa872c2f3c78b9d9bb4348caa5bcc70dee0c9e1fcf8e4c1fd)
armu_fetch(e2e_fetched alpine-simdjson-4.2.4-r0.apk ${alpine}/main/aarch64/simdjson-4.2.4-r0.apk
  8e35f0644c8157c0d5ccdaaf001e70bb6640777b1b680e714e6a453d178829fd)  # Apache-2.0 OR MIT
armu_fetch(e2e_fetched alpine-simdutf-9.0.0-r0.apk ${alpine}/main/aarch64/simdutf-9.0.0-r0.apk
  336f5dfe8b0f784462cbccb4b58f71c15d64388c784ebca8568c8615b6f3c6b2)  # Apache-2.0 OR MIT
armu_fetch(e2e_fetched alpine-zstd-libs-1.6.0-r1.apk ${alpine}/main/aarch64/zstd-libs-1.6.0-r1.apk
  923a9b5fffbc8272ce65b67fa7f768a9e3ea55c395b36030dc11635f29645eae)  # BSD-3-Clause OR GPL-2.0-or-later
armu_fetch(e2e_fetched alpine-php85-8.5.13-r0.apk ${alpine}/community/aarch64/php85-8.5.13-r0.apk
  5bb91dca54693620b02f11e5dd7630165d4eda423e51b712d79b3679a0ffec76)  # PHP-3.01 BSD-3-Clause LGPL-2.0-or-later MIT Zend-2.0 Apache-2.0
armu_fetch(e2e_fetched alpine-php85-common-8.5.13-r0.apk ${alpine}/community/aarch64/php85-common-8.5.13-r0.apk
  418881d41973c9d97e250f9c6a252f1af2416fd38dcc5d18f50491a0e45aa27d)  # PHP-3.01 BSD-3-Clause LGPL-2.0-or-later MIT Zend-2.0 Apache-2.0
armu_fetch(e2e_fetched alpine-argon2-libs-20190702-r5.apk ${alpine}/main/aarch64/argon2-libs-20190702-r5.apk
  bf0e590b2f276be4603de1ae94e6bc2631505d766abc70c37a91ea34e25e209e)  # Apache-2.0 OR CC0-1.0
armu_fetch(e2e_fetched alpine-libedit-20260508.3.1-r1.apk ${alpine}/main/aarch64/libedit-20260508.3.1-r1.apk
  3055936ce398b3657fe6b0c7c6ce95618bfb2b21364d7aea823a192bb8237ac3)
armu_fetch(e2e_fetched alpine-pcre2-10.49-r0.apk ${alpine}/main/aarch64/pcre2-10.49-r0.apk
  03efd0b29f7f38deb10a9ccb54f56e19683eb7ac27eb1f347e6dbd2e59ea000d)
armu_fetch(e2e_fetched alpine-libxml2-2.13.9-r5.apk ${alpine}/main/aarch64/libxml2-2.13.9-r5.apk
  1b955e97abfb07f24a1d6d4b7699be8f4f55fc180fd1f8191408335c36bf603c)
armu_fetch(e2e_fetched alpine-sqlite-3.53.4-r0.apk ${alpine}/main/aarch64/sqlite-3.53.4-r0.apk
  753f39e446fa0208a58323147e568326c8426454dc4f7ccc4b375d7e6dd19b3b)  # blessing
armu_fetch(e2e_fetched alpine-git-2.54.1-r0.apk ${alpine}/main/aarch64/git-2.54.1-r0.apk
  6a9dc5e00013a8daecedd1c2951ec16fc69f0e5ade6847db81e86a9e658323b7)  # GPL-2.0-only
armu_fetch(e2e_fetched alpine-libcurl-8.23.0-r0.apk ${alpine}/main/aarch64/libcurl-8.23.0-r0.apk
  64ae89f6e5d318ed5209778232191806ce49644ce9e09540b7d7830a5330d127)  # curl
armu_fetch(e2e_fetched alpine-ca-certificates-bundle-20261020-r0.apk ${alpine}/main/aarch64/ca-certificates-bundle-20261020-r0.apk
  d0a573c27d337c369ad3abe3f39f09ffe67b95af23861577a8d134738375176a)  # MPL-2.0 AND MIT
armu_fetch(e2e_fetched alpine-libidn2-2.3.8-r0.apk ${alpine}/main/aarch64/libidn2-2.3.8-r0.apk
  d02ffda4510652f89c5fb89cd2e7ff721afb0c74e7d75476ad60bebe7ac0ae20)  # GPL-2.0-or-later OR LGPL-3.0-or-later
armu_fetch(e2e_fetched alpine-libunistring-1.4.2-r0.apk ${alpine}/main/aarch64/libunistring-1.4.2-r0.apk
  58abfcbce2459071c505771a572a79953d6043d72b643ed0d5285ca39cdaf85c)  # GPL-2.0-or-later OR LGPL-3.0-or-later
armu_fetch(e2e_fetched alpine-libpsl-0.21.5-r3.apk ${alpine}/main/aarch64/libpsl-0.21.5-r3.apk
  b31e91371425d5f80c1db5cba2a849956b65c802add0b49de844b2ca961aa8da)
# Debian packages (trixie, arm64, from the snapshot archive at one timestamp, which keeps every version): glibc and the programs of examples/node-program/test/glibc.test.ts and
# resolve_programs.test.ts with the libraries they link.
set(debian https://snapshot.debian.org/archive/debian/20261201T023649Z/pool/main)
armu_fetch(e2e_fetched debian-libc6-2.41-12_deb13u5.deb ${debian}/g/glibc/libc6_2.41-12%2Bdeb13u5_arm64.deb
  0966fc3da1a26cc57647c68b5736f791b6e7eb498173a7993f63b6c89b4ed4f5)  # LGPL-2.1-or-later
armu_fetch(e2e_fetched debian-libgcc-s1-14.2.0-19.deb ${debian}/g/gcc-14/libgcc-s1_14.2.0-19_arm64.deb
  1108bc87879833d6d9a145f22a4a15cddb34e065b4b5f4b97bee586adbac2851)  # GPL-3.0-or-later WITH GCC-exception-3.1
armu_fetch(e2e_fetched debian-coreutils-9.7-3.deb ${debian}/c/coreutils/coreutils_9.7-3_arm64.deb
  99b2531e8d16e4f2d3f239ae3cb57913ec1f43764d2d6cd5c69154cbb1e57f3e)  # GPL-3.0-or-later
armu_fetch(e2e_fetched debian-grep-3.11-4_b1.deb ${debian}/g/grep/grep_3.11-4%2Bb1_arm64.deb
  6f7257fbec0197bd54b2347861ff01e2c4e8411790b0df20242483615324fe66)  # GPL-3.0-or-later
armu_fetch(e2e_fetched debian-sed-4.9-2_deb13u1.deb ${debian}/s/sed/sed_4.9-2%2Bdeb13u1_arm64.deb
  c654fa045de8cc722855b8db59990b703cb7299c897c6e187bf949d42df82b62)  # GPL-3.0-or-later
armu_fetch(e2e_fetched debian-busybox-1_1.37.0-6_b9.deb ${debian}/b/busybox/busybox_1.37.0-6%2Bb9_arm64.deb
  38bc174119c9f1f07073d1dc28464b672eb0a1402fdee3022198e3138420e3a0)  # GPL-2.0-only
armu_fetch(e2e_fetched debian-dash-0.5.12-12.deb ${debian}/d/dash/dash_0.5.12-12_arm64.deb
  ce4c8688a1a3ea510186ba95aba74d4c49863094e47e1effc0b602839e840c04)  # BSD-3-Clause AND GPL-2.0-or-later
armu_fetch(e2e_fetched debian-libacl1-2.3.2-2_b1.deb ${debian}/a/acl/libacl1_2.3.2-2%2Bb1_arm64.deb
  10b2399169e42e6d8db55944116cb2ed61caab997cf700acb83de0b0668e5721)  # LGPL-2.1-or-later
armu_fetch(e2e_fetched debian-libattr1-1_2.5.2-3.deb ${debian}/a/attr/libattr1_2.5.2-3_arm64.deb
  25057d7bfba969a76cdf18ae88ce7ff6e664520726ddf02cdde97c03d5e9a43c)  # LGPL-2.1-or-later
armu_fetch(e2e_fetched debian-libselinux1-3.8.1-1.deb ${debian}/libs/libselinux/libselinux1_3.8.1-1_arm64.deb
  fc13da4c7783b8f4361d92ef1045931f298d1b0ac78ed1a85c2232615f49fc6f)  # LicenseRef-Public-Domain
armu_fetch(e2e_fetched debian-libgmp10-2_6.3.0_dfsg-3.deb ${debian}/g/gmp/libgmp10_6.3.0%2Bdfsg-3_arm64.deb
  a27bbc27f119161ea9702c8dd66f54131cdf0d2ca73000f50ea91ef2fdfef0fb)  # LGPL-3.0-or-later OR GPL-2.0-or-later
armu_fetch(e2e_fetched debian-libpcre2-8-0-10.46-1_deb13u3.deb ${debian}/p/pcre2/libpcre2-8-0_10.46-1~deb13u3_arm64.deb
  1a02b7129990690ea095fd35d7ace6853742923d158019e1fb4ef27efd2c51a7)
armu_fetch(e2e_fetched debian-libcap2-1_2.75-10_deb13u1_b3.deb ${debian}/libc/libcap2/libcap2_2.75-10%2Bdeb13u1%2Bb3_arm64.deb
  863aa5b9cdf6f80010b48982d4639126b09a89eeef2c0c5c7be226297c811581)  # BSD-3-Clause OR GPL-2.0-only
armu_fetch(e2e_fetched debian-xz-utils-5.8.1-1_deb13u2.deb ${debian}/x/xz-utils/xz-utils_5.8.1-1%2Bdeb13u2_arm64.deb
  d2151cc127dfc9948255ed40c271ff0683d9cf9553933a8b94cb29068ab5e715)  # GPL-2.0-or-later AND 0BSD
armu_fetch(e2e_fetched debian-liblzma5-5.8.1-1_deb13u2.deb ${debian}/x/xz-utils/liblzma5_5.8.1-1%2Bdeb13u2_arm64.deb
  88f3aa499dc30edf01b9209ab40f11e37edfbecef971f84f4721de1874ed4827)
armu_fetch(e2e_fetched debian-gawk-1_5.2.1-2_b2.deb ${debian}/g/gawk/gawk_5.2.1-2%2Bb2_arm64.deb
  0c040f686b0dd34387c0aa69848dd9f29741043821a843b480c38a1cf5956142)  # GPL-3.0-or-later
armu_fetch(e2e_fetched debian-libsigsegv2-2.14-1_b2.deb ${debian}/libs/libsigsegv/libsigsegv2_2.14-1%2Bb2_arm64.deb
  4fd72af654e2a72c84093cc2a38c856fba9492ecd828721117867e99c2c9cd92)  # GPL-2.0-or-later
armu_fetch(e2e_fetched debian-libmpfr6-4.2.2-1.deb ${debian}/m/mpfr4/libmpfr6_4.2.2-1_arm64.deb
  628a4ef58cc6815880f72e9d3953984a379a017e4042bc575f1fcbf3954d79ac)  # LGPL-3.0-or-later
armu_fetch(e2e_fetched debian-libreadline8t64-8.2-6.deb ${debian}/r/readline/libreadline8t64_8.2-6_arm64.deb
  f78ff432b2a627bc04f7eef0e6e2696501c9e06feca748a5b741d5e594429033)  # GPL-3.0-or-later
armu_fetch(e2e_fetched debian-libtinfo6-6.5_20250216-2.deb ${debian}/n/ncurses/libtinfo6_6.5%2B20250216-2_arm64.deb
  2a747f7fff3c2347c357387a7133df997410f07ba1b1df1a1461a97bd7fbc2fc)  # X11
armu_fetch(e2e_fetched debian-libssl3t64-3.5.9-1_deb13u1.deb ${debian}/o/openssl/libssl3t64_3.5.9-1~deb13u1_arm64.deb
  18edc2b123e8e81efcc14ea5502454b4505285aa9d3325c22315e9304acb25ca)  # Apache-2.0
armu_fetch(e2e_fetched debian-zlib1g-1_1.3.dfsg_really1.3.1-1_deb13u1.deb ${debian}/z/zlib/zlib1g_1.3.dfsg%2Breally1.3.1-1%2Bdeb13u1_arm64.deb
  0e41b3d7ad8ad7fcd36dd4d61ca91a70018478fc4af652e044f4be770784ddff)  # Zlib
armu_fetch(e2e_fetched debian-libzstd1-1.5.7_dfsg-1.deb ${debian}/libz/libzstd/libzstd1_1.5.7%2Bdfsg-1_arm64.deb
  924540bd59fdbfa77a0604360efdaca54411a43daf11c7e002a3c64791b67448)  # BSD-3-Clause OR GPL-2.0-only
armu_fetch(e2e_fetched debian-diffutils-1_3.10-4.deb ${debian}/d/diffutils/diffutils_3.10-4_arm64.deb
  85cfb5576fa43ba2bd2047c53140fb465b929753048e53eb0fe6482ed343a5b9)  # GPL-3.0-or-later
armu_fetch(e2e_fetched debian-findutils-4.10.0-3.deb ${debian}/f/findutils/findutils_4.10.0-3_arm64.deb
  c8b505ce907c293031095b3a237cb231967963b1d5aa8b1699aff45ccec3158a)  # GPL-3.0-or-later
armu_fetch(e2e_fetched debian-tar-1.35_dfsg-3.1.deb ${debian}/t/tar/tar_1.35%2Bdfsg-3.1_arm64.deb
  c460a8294202ca3802b7c703b0bd70dd8bda1f2fc8785839595cf9d5e060d71b)  # GPL-3.0-or-later
armu_fetch(e2e_fetched debian-gzip-1.13-1_deb13u1.deb ${debian}/g/gzip/gzip_1.13-1%2Bdeb13u1_arm64.deb
  02f83e5b4351ab4caa54f0405a334943dcd4986fdce740072bbda7b3c844e1f6)  # GPL-3.0-or-later
armu_fetch(e2e_fetched debian-libcrypt1-4.4.38-1.deb ${debian}/libx/libxcrypt/libcrypt1_4.4.38-1_arm64.deb
  b9aaa808aa3812b3de3e54eb5dfb16762c1779db032604abef2354c02fdc29b8)  # LGPL-2.1-or-later
armu_fetch(e2e_fetched debian-perl-base-5.40.1-6_deb13u1.deb ${debian}/p/perl/perl-base_5.40.1-6%2Bdeb13u1_arm64.deb
  4cee6f6b5b4b501d82118c56aa31bbefc2491415bc03a00e21bdacff2406b288)  # Artistic-1.0-Perl OR GPL-1.0-or-later
# Arm's feature description of the architecture (AARCHMRS, BSD-3-Clause), which packages/core/test/levels.test.ts compares with the levels of the core: the file of cmake/generated.cmake.
armu_fetch(e2e_fetched aarchmrs-Features.json)
# The source archive of Node v26.14.0 (MIT; it holds other licences, of which only test/ and the four Node-API headers of src/ are read): packages/node-api/test/guests/build_node_tests.ts builds
# the test add-ons of test/js-native-api and test/node-api from it, and packages/node-api/test/entry.test.ts compiles its add-on against the headers. The fixture is its own, so that
# the other e2e tests do not wait for 120 MB.
armu_fetch(node_api_fetched node-v26.14.0.tar.gz https://nodejs.org/dist/v26.14.0/node-v26.14.0.tar.gz
  1e922b2dfe8f04a58e8af7c1f77caf0e346a5095a9f84a928c8a10cbfcb91c0e)
