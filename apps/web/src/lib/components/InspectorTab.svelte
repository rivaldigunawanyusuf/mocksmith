<script lang="ts">
	import { Activity, ArrowRight, Pause, Play, Search, X } from '@lucide/svelte';
	import type { RequestLog, RequestLogSummary } from '../api/types';
	import type { WorkspaceState } from '../state/workspace.svelte';
	import { clockTime, errorMessage, formatMs, prettyJson } from '../utils/format';
	import MethodBadge from './MethodBadge.svelte';
	import StatusBadge from './StatusBadge.svelte';

	interface Props {
		ws: WorkspaceState;
		onopenendpoints: () => void;
	}
	let { ws, onopenendpoints }: Props = $props();

	type StatusFilter = 'all' | '2xx' | '4xx' | '5xx';

	let statusFilter = $state<StatusFilter>('all');
	let search = $state('');
	let showWorkspace = $state(false);
	let selectedId = $state<number | null>(null);
	let detail = $state<RequestLog | null>(null);
	let detailLoading = $state(false);
	let detailError = $state<string | null>(null);
	let detailTab = $state<'headers' | 'request' | 'response'>('headers');
	let detailToken = 0;

	const filtered = $derived.by(() => {
		const needle = search.trim().toLowerCase();
		return ws.logs.filter((log) => {
			if (!showWorkspace && log.origin === 'workspace') return false;
			if (statusFilter === '2xx' && !(log.status >= 200 && log.status < 300)) return false;
			if (statusFilter === '4xx' && !(log.status >= 400 && log.status < 500)) return false;
			if (statusFilter === '5xx' && log.status < 500) return false;
			if (needle) {
				const haystack = `${log.method} ${log.path} ${log.endpoint_id ?? ''} ${log.status}`.toLowerCase();
				if (!haystack.includes(needle)) return false;
			}
			return true;
		});
	});

	const counts = $derived.by(() => {
		const base = ws.logs.filter((log) => showWorkspace || log.origin !== 'workspace');
		return {
			all: base.length,
			'2xx': base.filter((log) => log.status >= 200 && log.status < 300).length,
			'4xx': base.filter((log) => log.status >= 400 && log.status < 500).length,
			'5xx': base.filter((log) => log.status >= 500).length
		};
	});

	$effect(() => {
		const id = selectedId;
		const token = ++detailToken;
		if (id === null) {
			detail = null;
			detailLoading = false;
			detailError = null;
			return;
		}
		detailLoading = true;
		detailError = null;
		detail = null;
		ws.fetchLogDetail(id)
			.then((result) => {
				if (token !== detailToken) return;
				detail = result;
				detailLoading = false;
			})
			.catch((err) => {
				if (token !== detailToken) return;
				detailError = errorMessage(err);
				detailLoading = false;
			});
	});

	function select(log: RequestLogSummary): void {
		if (selectedId === log.id) {
			selectedId = null;
			return;
		}
		selectedId = log.id;
		detailTab = 'headers';
	}

	function originLabel(origin: string): string {
		switch (origin) {
			case 'workspace':
				return 'workspace';
			case 'mcp':
				return 'mcp';
			default:
				return 'external';
		}
	}
</script>

<div class="flex h-full min-h-0">
	<section class="flex min-w-0 flex-1 flex-col">
		<div class="flex flex-wrap items-center gap-2 border-b border-line bg-surface px-4 py-2.5">
			<div class="inline-flex rounded-lg border border-line p-0.5" role="group" aria-label="Filter by status class">
				{#each [{ id: 'all', label: 'All' }, { id: '2xx', label: '2xx' }, { id: '4xx', label: '4xx' }, { id: '5xx', label: '5xx' }] as option (option.id)}
					<button
						type="button"
						class="h-7 rounded-md px-2.5 font-mono text-[12px] transition-colors {statusFilter ===
						option.id
							? 'bg-elevated font-medium text-ink'
							: 'text-ink-2 hover:text-ink'}"
						aria-pressed={statusFilter === option.id}
						onclick={() => (statusFilter = option.id as StatusFilter)}
					>
						{option.label}
						<span class="ml-1 tabular-nums text-ink-3">{counts[option.id as StatusFilter]}</span>
					</button>
				{/each}
			</div>

			<div class="relative">
				<Search size={14} class="pointer-events-none absolute top-1/2 left-2.5 -translate-y-1/2 text-ink-3" />
				<label class="sr-only" for="inspector-search">Search requests</label>
				<input
					id="inspector-search"
					type="search"
					bind:value={search}
					placeholder="Filter by path or status…"
					class="h-8 w-52 rounded-lg border border-line bg-canvas pr-2.5 pl-8 text-[13px] text-ink placeholder:text-ink-3"
				/>
			</div>

			<label class="inline-flex cursor-pointer items-center gap-1.5 text-[12px] text-ink-2">
				<input type="checkbox" bind:checked={showWorkspace} class="h-3.5 w-3.5 accent-[var(--ms-accent)]" />
				Show workspace traffic
			</label>

			<div class="ml-auto flex items-center gap-2">
				<span
					class="inline-flex h-7 items-center gap-1.5 rounded-lg border border-line px-2.5 text-[12px] text-ink-2"
					title="Server-sent event stream status"
				>
					<span
						class="h-1.5 w-1.5 rounded-full"
						style="background: {ws.streamPaused
							? 'var(--ms-pulse-warn)'
							: ws.sseStatus === 'open'
								? 'var(--ms-pulse-ok)'
								: 'var(--ms-border-control)'}"
					></span>
					{ws.streamPaused ? 'Paused' : ws.sseStatus === 'open' ? 'Streaming' : 'Connecting…'}
				</span>
				<button
					type="button"
					class="inline-flex h-8 items-center gap-1.5 rounded-lg border border-line px-2.5 text-[12px] text-ink-2 transition-colors hover:bg-elevated hover:text-ink"
					onclick={() => ws.togglePauseStream()}
					aria-pressed={ws.streamPaused}
				>
					{#if ws.streamPaused}
						<Play size={13} /> Resume stream
					{:else}
						<Pause size={13} /> Pause stream
					{/if}
				</button>
			</div>
		</div>

		{#if ws.streamPaused}
			<div class="border-b border-line bg-warn-tint px-4 py-1.5 text-[12px] text-warn">
				Stream paused. New requests are still logged on the server and will appear when you resume.
			</div>
		{/if}

		<div class="min-h-0 flex-1 overflow-auto">
			{#if filtered.length === 0}
				<div class="flex h-full flex-col items-center justify-center gap-2 px-6 py-16 text-center">
					<Activity size={22} class="text-ink-3" />
					<p class="text-[14px] font-medium">
						{ws.logs.length === 0 ? 'No requests yet' : 'No requests match these filters'}
					</p>
					<p class="max-w-sm text-[13px] text-ink-2">
						{ws.logs.length === 0
							? 'Click Test Live on any endpoint or call the Base URL from your app.'
							: 'Try another status class, clear the search, or show workspace traffic.'}
					</p>
					{#if ws.logs.length === 0}
						<button
							type="button"
							class="mt-1 inline-flex h-8 items-center gap-1.5 rounded-lg bg-primary px-3 text-[13px] font-medium text-on-primary hover:opacity-90"
							onclick={onopenendpoints}
						>
							Open endpoints <ArrowRight size={14} />
						</button>
					{:else}
						<button
							type="button"
							class="mt-1 text-[13px] font-medium text-accent hover:underline"
							onclick={() => {
								statusFilter = 'all';
								search = '';
								showWorkspace = true;
							}}
						>
							Reset filters
						</button>
					{/if}
				</div>
			{:else}
				<table class="w-full min-w-[680px] border-collapse text-left">
					<thead class="sticky top-0 z-[1] bg-surface">
						<tr class="border-b border-line text-[11px] font-medium text-ink-3">
							<th class="px-3 py-2 font-medium">Time</th>
							<th class="px-3 py-2 font-medium">Method</th>
							<th class="px-3 py-2 font-medium">Path</th>
							<th class="px-3 py-2 font-medium">Status</th>
							<th class="px-3 py-2 font-medium">Latency</th>
							<th class="px-3 py-2 font-medium">Tags</th>
						</tr>
					</thead>
					<tbody>
						{#each filtered as log (log.id)}
							<tr
								class="h-9 cursor-pointer border-b border-line/70 transition-colors {selectedId ===
								log.id
									? 'bg-elevated'
									: 'hover:bg-elevated/60'}"
								onclick={() => select(log)}
							>
								<td class="px-3 py-1 font-mono text-[12px] tabular-nums whitespace-nowrap text-ink-3">
									{clockTime(log.received_at)}
								</td>
								<td class="px-3 py-1"><MethodBadge method={log.method} /></td>
								<td class="max-w-[280px] truncate px-3 py-1 font-mono text-[12px] text-ink" title={log.path}>
									{log.path.replace(/^\/api\/m\/[^/]+/, '') || '/'}
								</td>
								<td class="px-3 py-1"><StatusBadge status={log.status} /></td>
								<td class="px-3 py-1 font-mono text-[12px] tabular-nums whitespace-nowrap text-ink-2">
									{formatMs(log.duration_ms)}
									{#if log.simulated_delay_ms > 0}
										<span class="text-ink-3"> +{log.simulated_delay_ms} ms simulated</span>
									{/if}
								</td>
								<td class="px-3 py-1">
									<div class="flex flex-wrap items-center gap-1">
										{#if log.chaos.length > 0}
											<span
												class="rounded-[4px] bg-warn-tint px-1.5 py-0.5 text-[11px] text-warn"
												title={`Chaos applied: ${log.chaos.join(', ')}`}>chaos</span
											>
										{/if}
										{#if log.origin !== 'external'}
											<span class="rounded-[4px] bg-elevated px-1.5 py-0.5 font-mono text-[11px] text-ink-2">
												{originLabel(log.origin)}
											</span>
										{/if}
									</div>
								</td>
							</tr>
						{/each}
					</tbody>
				</table>
			{/if}
		</div>
	</section>

	<!-- Detail drawer -->
	{#if selectedId !== null}
		<aside class="flex w-[440px] shrink-0 flex-col border-l border-line bg-surface max-lg:fixed max-lg:inset-y-0 max-lg:right-0 max-lg:z-30 max-lg:w-[min(440px,100vw)] max-lg:shadow-2xl">
			<div class="flex items-center justify-between border-b border-line px-4 py-2.5">
				<h2 class="text-[13px] font-medium">Request #{selectedId}</h2>
				<button
					type="button"
					class="inline-flex h-7 w-7 items-center justify-center rounded-lg text-ink-3 transition-colors hover:bg-elevated hover:text-ink"
					onclick={() => (selectedId = null)}
					aria-label="Close request details"
				>
					<X size={15} />
				</button>
			</div>

			{#if detailLoading}
				<div class="space-y-2 p-4">
					<div class="h-8 animate-pulse rounded-lg bg-elevated"></div>
					<div class="h-24 animate-pulse rounded-lg bg-elevated"></div>
					<div class="h-24 animate-pulse rounded-lg bg-elevated"></div>
				</div>
			{:else if detailError}
				<div class="m-4 rounded-lg border border-err/40 bg-err-tint px-3 py-2 text-[13px] text-err" role="alert">
					Could not load request #{selectedId}: {detailError}
				</div>
			{:else if detail}
				<div class="border-b border-line px-4 py-3">
					<div class="flex flex-wrap items-center gap-2">
						<MethodBadge method={detail.method} />
						<StatusBadge status={detail.status} />
						<span class="font-mono text-[12px] tabular-nums text-ink-2">
							{formatMs(detail.duration_ms)}
						</span>
						{#if detail.simulated_delay_ms > 0}
							<span class="font-mono text-[11px] tabular-nums text-ink-3">
								+{detail.simulated_delay_ms} ms simulated
							</span>
						{/if}
						<span class="font-mono text-[11px] tabular-nums text-ink-3">
							{detail.response_size_bytes} B
						</span>
					</div>
					<p class="mt-2 font-mono text-[12px] break-all text-ink">{detail.path}</p>
					<dl class="mt-2 grid grid-cols-[88px_1fr] gap-x-2 gap-y-1 text-[12px]">
						<dt class="text-ink-3">Endpoint</dt>
						<dd class="font-mono text-ink-2">{detail.endpoint_id ?? 'unmatched'}</dd>
						<dt class="text-ink-3">Origin</dt>
						<dd class="font-mono text-ink-2">{detail.origin}</dd>
						{#if detail.chaos.length > 0}
							<dt class="text-ink-3">Chaos</dt>
							<dd class="font-mono text-warn">{detail.chaos.join(', ')}</dd>
						{/if}
						{#if detail.query}
							<dt class="text-ink-3">Query</dt>
							<dd class="font-mono break-all text-ink-2">{detail.query}</dd>
						{/if}
					</dl>
				</div>

				<div class="flex items-center gap-1 border-b border-line px-3 py-1.5" role="tablist" aria-label="Request detail">
					{#each ['headers', 'request', 'response'] as tab (tab)}
						<button
							type="button"
							role="tab"
							aria-selected={detailTab === tab}
							class="h-7 rounded-md px-2.5 text-[12px] capitalize transition-colors {detailTab === tab
								? 'bg-elevated font-medium text-ink'
								: 'text-ink-2 hover:text-ink'}"
							onclick={() => (detailTab = tab as 'headers' | 'request' | 'response')}
						>
							{tab}
						</button>
					{/each}
				</div>

				<div class="min-h-0 flex-1 overflow-auto p-4">
					{#if detailTab === 'headers'}
						{#if Object.keys(detail.request_headers).length === 0}
							<p class="text-[13px] text-ink-3">No headers recorded.</p>
						{:else}
							<dl class="space-y-1.5 font-mono text-[12px]">
								{#each Object.entries(detail.request_headers) as [name, value] (name)}
									<div class="grid grid-cols-[150px_1fr] gap-2">
										<dt class="truncate text-ink-3">{name}</dt>
										<dd class="break-all text-ink">{typeof value === 'string' ? value : JSON.stringify(value)}</dd>
									</div>
								{/each}
							</dl>
							<p class="mt-3 text-[11px] text-ink-3">
								Sensitive headers are stored as [REDACTED]. Cookie values never reach the browser.
							</p>
						{/if}
					{:else if detailTab === 'request'}
						{#if detail.request_body}
							<pre class="overflow-auto font-mono text-[12px] leading-5 whitespace-pre-wrap text-ink">{prettyJson(detail.request_body)}</pre>
						{:else}
							<p class="text-[13px] text-ink-3">No request body.</p>
						{/if}
					{:else if detail.response_body}
						<pre class="overflow-auto font-mono text-[12px] leading-5 whitespace-pre-wrap text-ink">{prettyJson(detail.response_body)}</pre>
					{:else}
						<p class="text-[13px] text-ink-3">No response body.</p>
					{/if}
				</div>
			{/if}
		</aside>
	{/if}
</div>
