<script lang="ts">
	import { Handle, Position, type Node, type NodeProps } from '@xyflow/svelte';
	import { Lock } from '@lucide/svelte';
	import type { EndpointNodeData } from '../../flow';
	import { formatMs, toneStroke } from '../../utils/format';
	import MethodBadge from '../MethodBadge.svelte';

	let { data, selected }: NodeProps<Node<EndpointNodeData, 'endpoint'>> = $props();

	const pulseColor = $derived(data.pulseTone ? toneStroke[data.pulseTone] : 'var(--ms-border-control)');
	const liveColor = $derived(
		data.live
			? data.live.status >= 500
				? toneStroke.err
				: data.live.status >= 400
					? toneStroke.warn
					: toneStroke.ok
			: 'var(--ms-border-control)'
	);
</script>

<div
	class="relative w-[264px] rounded-xl border bg-surface px-3 py-2.5 shadow-sm transition-opacity duration-200 {selected
		? 'border-accent ring-2 ring-accent/40'
		: 'border-line'} {data.dimmed ? 'opacity-30' : 'opacity-100'}"
>
	<Handle type="target" position={Position.Left} class="h-2! w-2! border-0! bg-line-control!" />
	<Handle type="source" position={Position.Right} class="h-2! w-2! border-0! bg-line-control!" />

	<div class="flex items-center gap-2">
		<MethodBadge method={data.method} />
		<p class="min-w-0 flex-1 truncate font-mono text-[12px] text-ink" title={data.path}>
			{data.path}
		</p>
		{#if data.authRequired}
			<span class="text-ink-3" title="Requires a bearer token">
				<Lock size={12} />
			</span>
		{/if}
		<span class="relative inline-flex h-2 w-2 shrink-0">
			{#if data.pulseTone}
				<span class="ms-ring absolute inset-0 rounded-full" style="background: {pulseColor}"></span>
			{/if}
			<span
				class="relative inline-block h-2 w-2 rounded-full"
				style="background: {liveColor}"
			></span>
		</span>
	</div>

	<p class="mt-1.5 truncate text-[12px] leading-4 text-ink-3">{data.summary}</p>

	{#if data.live}
		<div class="mt-1.5 flex flex-wrap items-center gap-x-1.5 font-mono text-[11px] tabular-nums text-ink-3">
			<span class="font-medium" style="color: {liveColor}">{data.live.status}</span>
			<span>· {formatMs(data.live.durationMs)}</span>
			{#if data.live.simulatedMs > 0}
				<span>· +{data.live.simulatedMs} ms simulated</span>
			{/if}
			{#if data.live.coalesced > 0}
				<span title="Requests coalesced into one pulse">· ×{data.live.coalesced + 1}</span>
			{/if}
		</div>
	{/if}

	{#if data.chaosActive}
		<span
			class="absolute -top-1 -right-1 h-2.5 w-2.5 rounded-full bg-warn ring-2 ring-surface"
			title="Chaos rule active"
		></span>
	{/if}
</div>
