// The files of dist/ whose names end in .bin (the musl, the library and the stand-in program that the package ships beside its modules), as a bundler of workers imports them: bytes.
declare module '*.bin' {
  const bytes: ArrayBuffer;
  export default bytes;
}
