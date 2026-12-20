<script lang="ts">
	import { ShieldCheck, Sparkles } from '@lucide/svelte';
	import { provenanceLabel, toneBadgeClass } from '../utils/format';

	interface Props {
		provenance: string;
		title?: string;
	}
	let { provenance, title }: Props = $props();
	const isInferred = $derived(provenance === 'ai_inferred');
	const tone = $derived(
		provenance === 'ai_inferred'
			? 'inferred'
			: provenance === 'schema_verified'
				? 'verified'
				: 'neutral'
	);
</script>

<span
	class="inline-flex h-5 items-center gap-1 rounded-[4px] px-2 text-[11px] font-medium {toneBadgeClass[
		tone
	]}"
	title={title ?? (isInferred ? 'Suggested by AI, review before use' : 'Parsed deterministically from the source')}
>
	{#if isInferred}
		<Sparkles size={12} />
	{:else}
		<ShieldCheck size={12} />
	{/if}
	{provenanceLabel(provenance)}
</span>
