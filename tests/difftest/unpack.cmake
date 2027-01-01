file(ARCHIVE_EXTRACT INPUT ${EXT}/remill-elfconv-8bfe808.tar.gz PATTERNS "${REMILL}/*")
file(ARCHIVE_EXTRACT INPUT ${EXT}/secp256k1-kmp-jni-android-0.19.0.aar PATTERNS jni/arm64-v8a/libsecp256k1-jni.so)
file(ARCHIVE_EXTRACT INPUT ${EXT}/sqlite-bundled-android-2.7.0.aar PATTERNS jni/arm64-v8a/libsqliteJni.so)
