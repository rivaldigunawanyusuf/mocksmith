<script lang="ts">
	import { statusTone, toneBadgeClass } from '../utils/format';

	interface Props {
		status: number;
		class?: string;
	}
	let { status, class: className = '' }: Props = $props();
</script>

<span
	class="inline-flex h-5 min-w-11 items-center justify-center rounded-[4px] px-1.5 font-mono text-[11px] font-medium tabular-nums {toneBadgeClass[
		statusTone(status)
	]} {className}"
>
	{status}
</span>
