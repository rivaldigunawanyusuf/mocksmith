<script lang="ts">
	import { Moon, Sun } from '@lucide/svelte';
	import { theme } from '../state/theme.svelte';
</script>

<button
	type="button"
	class="inline-flex h-8 w-8 items-center justify-center rounded-lg border border-line text-ink-2 transition-colors hover:bg-elevated hover:text-ink"
	onclick={() => theme.toggle()}
	title={theme.dark ? 'Switch to light theme' : 'Switch to dark theme'}
	aria-label={theme.dark ? 'Switch to light theme' : 'Switch to dark theme'}
>
	{#if theme.dark}
		<Sun size={15} />
	{:else}
		<Moon size={15} />
	{/if}
</button>
