<script lang="ts">
	import '@xyflow/svelte/dist/style.css';
	import {
		Background,
		BackgroundVariant,
		Controls,
		Panel,
		SvelteFlow,
		type Edge,
		type NodeTypes
	} from '@xyflow/svelte';
	import { ArrowUpRight, Pause, Play, X } from '@lucide/svelte';
	import { api } from '../api/client';
	import type { Endpoint, ProjectBlueprint, Resource, Screen } from '../api/types';
	import type { EndpointNodeData, FlowNode, ScreenNodeData, TableNodeData } from '../flow';
	import type { WorkspaceState } from '../state/workspace.svelte';
	import { formatMs, toneStroke } from '../utils/format';
	import EndpointNode from './flow/EndpointNode.svelte';
	import ScreenNode from './flow/ScreenNode.svelte';
	import TableNode from './flow/TableNode.svelte';
	import MethodBadge from './MethodBadge.svelte';
	import ProvenanceBadge from './ProvenanceBadge.svelte';

	interface Props {
		ws: WorkspaceState;
		onopenendpoint: (endpointId: string) => void;
		onopentable: (resourceName: string) => void;
	}
	let { ws, onopenendpoint, onopentable }: Props = $props();

	const nodeTypes = {
		screen: ScreenNode,
		endpoint: EndpointNode,
		table: TableNode
	} as unknown as NodeTypes;

	let nodes = $state.raw<FlowNode[]>([]);
	let edges = $state.raw<Edge[]>([]);
	let selectedId = $state<string | null>(null);
	let rowCounts = $state.raw<Record<string, number>>({});

	$effect(() => {
		const blueprint = ws.blueprint;
		const revision = ws.dataRevision;
		if (!blueprint) return;
		let cancelled = false;
		void revision;
		(async () => {
			const entries = await Promise.all(
				blueprint.resources.map(async (resource) => {
					try {
						const result = await api.listData(ws.projectId, resource.name, { limit: 1 });
						return [resource.name, result.meta.total] as const;
					} catch {
						return [resource.name, resource.seed.length] as const;
					}
				})
			);
			if (!cancelled) rowCounts = Object.fromEntries(entries);
		})();
		return () => {
			cancelled = true;
		};
	});

	function computeHighlight(selected: string | null, pairs: [string, string][]): Set<string> | null {
		if (!selected) return null;
		const adjacency = new Map<string, string[]>();
		for (const [source, target] of pairs) {
			adjacency.set(source, [...(adjacency.get(source) ?? []), target]);
			adjacency.set(target, [...(adjacency.get(target) ?? []), source]);
		}
		const seen = new Set<string>([selected]);
		const queue: string[] = [selected];
		while (queue.length > 0) {
			const current = queue.shift();
			if (current === undefined) break;
			for (const next of adjacency.get(current) ?? []) {
				if (!seen.has(next)) {
					seen.add(next);
					queue.push(next);
				}
			}
		}
		return seen;
	}

	$effect(() => {
		const blueprint: ProjectBlueprint | null = ws.blueprint;
		const pulses = ws.pulses;
		const liveMap = ws.liveByEndpoint;
		const chaosMap = ws.chaos;
		const counts = rowCounts;
		if (!blueprint) {
			nodes = [];
			edges = [];
			return;
		}
		const endpointById = new Map<string, Endpoint>(blueprint.endpoints.map((e) => [e.id, e]));
		const resourceByName = new Map<string, Resource>(blueprint.resources.map((r) => [r.name, r]));

		const pairs: [string, string][] = [];
		for (const screen of blueprint.screens) {
			for (const endpointId of new Set(screen.endpoint_ids)) {
				if (endpointById.has(endpointId)) pairs.push([`s:${screen.id}`, `e:${endpointId}`]);
			}
		}
		for (const endpoint of blueprint.endpoints) {
			if (endpoint.resource && resourceByName.has(endpoint.resource)) {
				pairs.push([`e:${endpoint.id}`, `t:${endpoint.resource}`]);
			}
		}
		const highlight = computeHighlight(selectedId, pairs);
		const dimmed = (id: string) => highlight !== null && !highlight.has(id);

		const nextNodes: FlowNode[] = [];
		const nextEdges: Edge[] = [];

		// Endpoints sit in a grid with one column per resource so large APIs stay readable.
		const groups = new Map<string, typeof blueprint.endpoints>();
		for (const endpoint of blueprint.endpoints) {
			const key = endpoint.resource ?? '';
			const group = groups.get(key);
			if (group) group.push(endpoint);
			else groups.set(key, [endpoint]);
		}
		let endpointColumns = [...groups.values()];
		const tallest = Math.max(1, ...endpointColumns.map((column) => column.length));
		if (endpointColumns.length > 8 || tallest > 12) {
			const rowsPerColumn = Math.max(8, Math.ceil(blueprint.endpoints.length / 6));
			const ordered = endpointColumns.flat();
			endpointColumns = [];
			for (let start = 0; start < ordered.length; start += rowsPerColumn) {
				endpointColumns.push(ordered.slice(start, start + rowsPerColumn));
			}
		}
		const endpointRows = Math.max(1, ...endpointColumns.map((column) => column.length));
		const endpointColumnWidth = 280;
		const endpointLeft = 340;
		const tableLeft = endpointLeft + Math.max(1, endpointColumns.length) * endpointColumnWidth + 120;
		const endpointPosition = new Map<string, { x: number; y: number }>();

		// Screens column
		const screens: Screen[] = blueprint.screens;
		const maxRows = Math.max(screens.length, endpointRows, blueprint.resources.length, 1);
		const screenSpacing = 92;
		const screenOffset = ((maxRows - screens.length) * screenSpacing) / 2;
		screens.forEach((screen, index) => {
			const id = `s:${screen.id}`;
			nextNodes.push({
				id,
				type: 'screen',
				position: { x: 0, y: screenOffset + index * screenSpacing },
				data: {
					kind: 'screen',
					screenId: screen.id,
					name: screen.name,
					endpointIds: screen.endpoint_ids,
					provenance: screen.provenance,
					dimmed: dimmed(id),
					highlighted: highlight?.has(id) ?? false
				}
			});
		});

		// Endpoints grid
		const endpointSpacing = 88;
		const endpointOffset = ((maxRows - endpointRows) * endpointSpacing) / 2;
		endpointColumns.forEach((column, columnIndex) => {
			column.forEach((endpoint, rowIndex) => {
				endpointPosition.set(endpoint.id, {
					x: endpointLeft + columnIndex * endpointColumnWidth,
					y: endpointOffset + rowIndex * endpointSpacing
				});
			});
		});
		blueprint.endpoints.forEach((endpoint) => {
			const id = `e:${endpoint.id}`;
			const touching = pairs
				.map(([source, target], pairIndex) => ({ source, target, pairIndex }))
				.filter((pair) => pair.source === id || pair.target === id);
			let pulseTone: 'ok' | 'warn' | 'err' | undefined;
			let latest = -1;
			for (const pair of touching) {
				const edgeId = edgeIdFor(pairs[pair.pairIndex]);
				const pulse = pulses[edgeId];
				if (pulse && pulse.startedAt > latest) {
					latest = pulse.startedAt;
					pulseTone = pulse.tone;
				}
			}
			const chaos = chaosMap[endpoint.id];
			const chaosActive = Boolean(
				chaos && (chaos.require_auth || chaos.delay_ms > 0 || chaos.force_status !== null)
			);
			nextNodes.push({
				id,
				type: 'endpoint',
				position: endpointPosition.get(endpoint.id) ?? { x: endpointLeft, y: 0 },
				data: {
					kind: 'endpoint',
					endpointId: endpoint.id,
					method: endpoint.method,
					path: endpoint.path,
					summary: endpoint.summary,
					provenance: endpoint.provenance,
					authRequired: endpoint.auth_required,
					chaosActive,
					live: liveMap[endpoint.id],
					pulseTone,
					dimmed: dimmed(id),
					highlighted: highlight?.has(id) ?? false
				}
			});
		});

		// Tables column
		const tableSpacing = 96;
		const tableOffset = ((maxRows - blueprint.resources.length) * tableSpacing) / 2;
		blueprint.resources.forEach((resource, index) => {
			const id = `t:${resource.name}`;
			nextNodes.push({
				id,
				type: 'table',
				position: { x: tableLeft, y: tableOffset + index * tableSpacing },
				data: {
					kind: 'table',
					resourceName: resource.name,
					label: resource.label,
					rowCount: counts[resource.name] ?? resource.seed.length,
					provenance: resource.provenance,
					dimmed: dimmed(id),
					highlighted: highlight?.has(id) ?? false
				}
			});
		});

		// Edges
		pairs.forEach(([source, target]) => {
			const edgeId = edgeIdFor([source, target]);
			const pulse = pulses[edgeId];
			const isDimmed = highlight !== null && !(highlight.has(source) && highlight.has(target));
			const isHighlighted = highlight !== null && highlight.has(source) && highlight.has(target);
			const endpointId = target.startsWith('e:')
				? target.slice(2)
				: source.startsWith('e:')
					? source.slice(2)
					: '';
			const live = endpointId ? liveMap[endpointId] : undefined;
			let stroke = 'var(--ms-edge)';
			let strokeWidth = 1.5;
			let pulseClass = '';
			if (isHighlighted) {
				stroke = 'var(--ms-accent)';
				strokeWidth = 2;
			}
			if (pulse) {
				stroke = toneStroke[pulse.tone];
				strokeWidth = 2;
				pulseClass = pulse.nonce % 2 === 0 ? 'ms-pulse-a' : 'ms-pulse-b';
			}
			const edge: Edge = {
				id: edgeId,
				source,
				target,
				type: 'smoothstep',
				class: pulseClass,
				style: `stroke: ${stroke}; stroke-width: ${strokeWidth}; opacity: ${isDimmed && !pulse ? 0.3 : 1};`,
				label: isHighlighted && live ? `${live.status} · ${formatMs(live.durationMs)}` : undefined,
				labelStyle: 'fill: var(--ms-ink-2); font-size: 11px; font-family: var(--font-mono);',
				interactionWidth: 18
			};
			nextEdges.push(edge);
		});

		nodes = nextNodes;
		edges = nextEdges;
	});

	function edgeIdFor([source, target]: [string, string]): string {
		const strip = (value: string) => value.slice(2);
		return `e:${strip(source)}->${strip(target)}`;
	}

	const selectedNode = $derived(nodes.find((node) => node.id === selectedId) ?? null);
	const selectedEndpoint = $derived.by(() => {
		const node = selectedNode;
		const blueprint = ws.blueprint;
		if (!node || !blueprint || node.data.kind !== 'endpoint') return null;
		const endpointId = (node.data as EndpointNodeData).endpointId;
		return blueprint.endpoints.find((endpoint) => endpoint.id === endpointId) ?? null;
	});
	const selectedScreen = $derived.by(() => {
		const node = selectedNode;
		const blueprint = ws.blueprint;
		if (!node || !blueprint || node.data.kind !== 'screen') return null;
		const screenId = (node.data as ScreenNodeData).screenId;
		return blueprint.screens.find((screen) => screen.id === screenId) ?? null;
	});
	const selectedTable = $derived.by(() => {
		const node = selectedNode;
		const blueprint = ws.blueprint;
		if (!node || !blueprint || node.data.kind !== 'table') return null;
		const resourceName = (node.data as TableNodeData).resourceName;
		return blueprint.resources.find((resource) => resource.name === resourceName) ?? null;
	});
	const selectedScreenEndpoints = $derived(
		(selectedScreen?.endpoint_ids ?? []).map((id) => ({
			id,
			endpoint: ws.blueprint?.endpoints.find((endpoint) => endpoint.id === id)
		}))
	);
	const selectedEndpointChaos = $derived(
		selectedEndpoint ? (ws.chaos[selectedEndpoint.id] ?? null) : null
	);

	function onKeydown(event: KeyboardEvent): void {
		if (event.key === 'Escape') selectedId = null;
	}
</script>

<svelte:window onkeydown={onKeydown} />

<div class="relative h-full w-full">
	<SvelteFlow
		class="ms-flow h-full w-full"
		bind:nodes
		bind:edges
		{nodeTypes}
		fitView
		fitViewOptions={{ padding: 0.18, maxZoom: 1.1 }}
		minZoom={0.25}
		maxZoom={1.6}
		nodesDraggable={false}
		nodesConnectable={false}
		elementsSelectable={true}
		proOptions={{ hideAttribution: true }}
		onnodeclick={({ node }) => {
			selectedId = selectedId === node.id ? null : node.id;
		}}
		onpaneclick={() => {
			selectedId = null;
		}}
	>
		<Background variant={BackgroundVariant.Dots} gap={20} size={1} patternColor="var(--ms-border)" />
		<Controls position="bottom-left" showLock={false} />

		<Panel position="top-left">
			<div class="flex flex-wrap items-center gap-2">
				<span
					class="inline-flex h-7 items-center gap-1.5 rounded-lg border border-line bg-surface px-2.5 text-[12px] text-ink-2"
				>
					<span
						class="h-1.5 w-1.5 rounded-full"
						style="background: {ws.sseStatus === 'open' ? 'var(--ms-pulse-ok)' : 'var(--ms-border-control)'}"
					></span>
					{ws.sseStatus === 'open' ? 'Live' : ws.sseStatus === 'connecting' ? 'Reconnecting…' : 'Offline'}
				</span>
				{#if ws.blueprint && ws.blueprint.screens.length === 0}
					<span
						class="inline-flex h-7 items-center rounded-lg border border-dashed border-line px-2.5 text-[12px] text-ink-3"
					>
						Add a screenshot to map screens
					</span>
				{/if}
				<span class="hidden items-center gap-3 px-1 text-[11px] text-ink-3 sm:inline-flex">
					<span>Screens</span>
					<span aria-hidden="true">→</span>
					<span>Endpoints</span>
					<span aria-hidden="true">→</span>
					<span>Tables</span>
				</span>
			</div>
		</Panel>

		<Panel position="top-right">
			<button
				type="button"
				class="inline-flex h-8 items-center gap-1.5 rounded-lg border border-line bg-surface px-2.5 text-[12px] text-ink-2 transition-colors hover:bg-elevated hover:text-ink"
				onclick={() => ws.togglePausePulse()}
				aria-pressed={ws.pulsePaused}
			>
				{#if ws.pulsePaused}
					<Play size={13} /> Resume live pulse
				{:else}
					<Pause size={13} /> Pause live pulse
				{/if}
			</button>
		</Panel>
	</SvelteFlow>

	{#if selectedNode}
		<aside
			class="absolute top-14 right-3 z-10 w-[300px] max-w-[calc(100%-24px)] rounded-[14px] border border-line bg-surface p-4 shadow-lg"
			aria-label="Node details"
		>
			<div class="flex items-start justify-between gap-3">
				<div class="min-w-0">
					<p class="text-[11px] font-medium tracking-wide text-ink-3 uppercase">
						{selectedNode.data.kind}
					</p>
					{#if selectedEndpoint}
						<div class="mt-1 flex items-center gap-2">
							<MethodBadge method={selectedEndpoint.method} />
							<p class="truncate font-mono text-[12px] text-ink" title={selectedEndpoint.path}>
								{selectedEndpoint.path}
							</p>
						</div>
					{:else if selectedScreen}
						<p class="mt-1 truncate text-[14px] font-medium">{selectedScreen.name}</p>
					{:else if selectedTable}
						<p class="mt-1 truncate text-[14px] font-medium">{selectedTable.label}</p>
						<p class="truncate font-mono text-[12px] text-ink-3">{selectedTable.name}</p>
					{/if}
				</div>
				<button
					type="button"
					class="inline-flex h-7 w-7 shrink-0 items-center justify-center rounded-lg text-ink-3 transition-colors hover:bg-elevated hover:text-ink"
					onclick={() => (selectedId = null)}
					aria-label="Close details"
				>
					<X size={15} />
				</button>
			</div>

			{#if selectedEndpoint}
				<p class="mt-2 text-[13px] leading-5 text-ink-2">{selectedEndpoint.summary}</p>
				<div class="mt-2 flex flex-wrap items-center gap-1.5">
					<ProvenanceBadge provenance={selectedEndpoint.provenance} />
					{#if selectedEndpoint.auth_required}
						<span class="rounded-[4px] bg-elevated px-2 py-0.5 text-[11px] text-ink-2">Auth required</span>
					{/if}
					{#if selectedEndpointChaos}
						<span class="rounded-[4px] bg-warn-tint px-2 py-0.5 text-[11px] text-warn">Chaos active</span>
					{/if}
				</div>
				{#if ws.liveByEndpoint[selectedEndpoint.id]}
					<div class="mt-3 rounded-lg border border-line bg-elevated px-2.5 py-2 font-mono text-[11px] tabular-nums text-ink-2">
						Last response: {ws.liveByEndpoint[selectedEndpoint.id].status} ·
						{formatMs(ws.liveByEndpoint[selectedEndpoint.id].durationMs)}
						{#if ws.liveByEndpoint[selectedEndpoint.id].simulatedMs > 0}
							· +{ws.liveByEndpoint[selectedEndpoint.id].simulatedMs} ms simulated
						{/if}
					</div>
				{/if}
				<div class="mt-3 flex flex-wrap gap-2">
					<button
						type="button"
						class="inline-flex h-8 items-center gap-1.5 rounded-lg bg-primary px-2.5 text-[12px] font-medium text-on-primary hover:opacity-90"
						onclick={() => onopenendpoint(selectedEndpoint.id)}
					>
						Open in API tab <ArrowUpRight size={13} />
					</button>
					{#if selectedEndpoint.resource}
						<button
							type="button"
							class="inline-flex h-8 items-center gap-1.5 rounded-lg border border-line px-2.5 text-[12px] text-ink-2 hover:bg-elevated hover:text-ink"
							onclick={() => onopentable(selectedEndpoint.resource ?? '')}
						>
							Open table
						</button>
					{/if}
				</div>
			{:else if selectedScreen}
				{#if selectedScreen.description}
					<p class="mt-2 text-[13px] leading-5 text-ink-2">{selectedScreen.description}</p>
				{/if}
				<div class="mt-2">
					<ProvenanceBadge provenance={selectedScreen.provenance} />
				</div>
				<ul class="mt-3 space-y-1">
					{#each selectedScreenEndpoints as item (item.id)}
						<li>
							<button
								type="button"
								class="flex w-full items-center gap-2 rounded-lg px-1.5 py-1 text-left hover:bg-elevated"
								onclick={() => (selectedId = `e:${item.id}`)}
							>
								{#if item.endpoint}
									<MethodBadge method={item.endpoint.method} />
									<span class="truncate font-mono text-[12px] text-ink">{item.endpoint.path}</span>
								{:else}
									<span class="truncate font-mono text-[12px] text-ink-3">{item.id}</span>
								{/if}
							</button>
						</li>
					{/each}
				</ul>
			{:else if selectedTable}
				<p class="mt-2 text-[13px] leading-5 text-ink-2">
					{selectedTable.description ?? 'Stored records for this resource.'}
				</p>
				<div class="mt-2 flex items-center gap-2">
					<ProvenanceBadge provenance={selectedTable.provenance} />
					<span class="font-mono text-[11px] tabular-nums text-ink-3">
						{rowCounts[selectedTable.name] ?? selectedTable.seed.length} rows
					</span>
				</div>
				<ul class="mt-3 max-h-52 space-y-1 overflow-y-auto pr-1">
					{#each selectedTable.fields as field (field.name)}
						<li class="flex items-center justify-between gap-2 text-[12px]">
							<span class="truncate font-mono text-ink">{field.name}</span>
							<span class="shrink-0 font-mono text-[11px] text-ink-3">
								{field.type}{#if field.references}→{field.references.resource}{/if}
							</span>
						</li>
					{/each}
				</ul>
				<div class="mt-3">
					<button
						type="button"
						class="inline-flex h-8 items-center gap-1.5 rounded-lg bg-primary px-2.5 text-[12px] font-medium text-on-primary hover:opacity-90"
						onclick={() => onopentable(selectedTable.name)}
					>
						Open in Data tab <ArrowUpRight size={13} />
					</button>
				</div>
			{/if}
		</aside>
	{/if}
</div>
