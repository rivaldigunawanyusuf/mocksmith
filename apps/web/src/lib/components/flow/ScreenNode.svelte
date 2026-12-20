<script lang="ts">
	import { Handle, Position, type Node, type NodeProps } from '@xyflow/svelte';
	import { Monitor } from '@lucide/svelte';
	import type { ScreenNodeData } from '../../flow';

	let { data, selected }: NodeProps<Node<ScreenNodeData, 'screen'>> = $props();
</script>

<div
	class="w-[220px] rounded-xl border bg-surface px-3 py-2.5 shadow-sm transition-opacity duration-200 {selected
		? 'border-accent ring-2 ring-accent/40'
		: 'border-line'} {data.dimmed ? 'opacity-30' : 'opacity-100'}"
>
	<Handle
		type="source"
		position={Position.Right}
		class="h-2! w-2! border-0! bg-line-control!"
	/>
	<div class="flex items-center gap-2">
		<span
			class="inline-flex h-7 w-7 shrink-0 items-center justify-center rounded-lg bg-elevated text-ink-2"
		>
			<Monitor size={14} />
		</span>
		<div class="min-w-0">
			<p class="truncate text-[13px] leading-4 font-medium">{data.name}</p>
			<p class="truncate font-mono text-[11px] text-ink-3">
				{data.endpointIds.length} endpoint{data.endpointIds.length === 1 ? '' : 's'}
			</p>
		</div>
	</div>
</div>
