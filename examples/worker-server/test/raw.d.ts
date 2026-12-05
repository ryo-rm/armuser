// What Vite's `?raw` import gives: the text of the file.
declare module '*?raw' {
  const text: string;
  export default text;
}
