// A file whose name ends in .bin, as Wrangler imports it: bytes.
declare module '*.bin' {
  const bytes: ArrayBuffer;
  export default bytes;
}
