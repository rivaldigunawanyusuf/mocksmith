<script lang="ts">
	import { Check, Copy } from '@lucide/svelte';

	interface Props {
		text: string;
		label?: string;
		title?: string;
		class?: string;
	}
	let { text, label, title = 'Copy', class: className = '' }: Props = $props();
	let copied = $state(false);
	let timer: number | null = null;

	async function copy(): Promise<void> {
		try {
			await navigator.clipboard.writeText(text);
		} catch {
			const area = document.createElement('textarea');
			area.value = text;
			area.style.position = 'fixed';
			area.style.opacity = '0';
			document.body.appendChild(area);
			area.select();
			try {
				document.execCommand('copy');
			} catch {
				// Nothing else to try; the label still reflects the attempt.
			}
			area.remove();
		}
		copied = true;
		if (timer !== null) window.clearTimeout(timer);
		timer = window.setTimeout(() => {
			copied = false;
		}, 1500);
	}

	$effect(() => {
		return () => {
			if (timer !== null) window.clearTimeout(timer);
		};
	});
</script>

<button
	type="button"
	class="inline-flex h-8 items-center gap-1.5 rounded-lg border border-line px-2.5 text-[13px] text-ink-2 transition-colors duration-150 hover:bg-elevated hover:text-ink {className}"
	onclick={copy}
	title={title}
	aria-label={title}
>
	{#if copied}
		<Check size={14} class="text-ok" />
	{:else}
		<Copy size={14} />
	{/if}
	{#if label}
		<span>{copied ? 'Copied' : label}</span>
	{/if}
</button>
