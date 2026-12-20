// Svelte's options for the admin page: TypeScript in components through
// Vite's own transform, nothing else.
import { vitePreprocess } from '@sveltejs/vite-plugin-svelte';

export default { preprocess: vitePreprocess() };
