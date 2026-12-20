<script lang="ts">
	import { methodTone, toneBadgeClass } from '../utils/format';

	interface Props {
		method: string;
		class?: string;
	}
	let { method, class: className = '' }: Props = $props();
</script>

<span
	class="inline-flex h-5 w-14 shrink-0 items-center justify-center rounded-[4px] font-mono text-[11px] font-medium {toneBadgeClass[
		methodTone(method)
	]} {className}"
>
	{method.toUpperCase()}
</span>
