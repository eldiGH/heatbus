// A file's text, as Vite inlines it. Not from `vite/client`, which brings the DOM's types, and a worker has no DOM.
declare module '*.svg?raw' {
  const text: string;
  export default text;
}
