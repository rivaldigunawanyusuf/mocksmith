<script lang="ts">
	import {
		ChevronDown,
		ChevronRight,
		LoaderCircle,
		Play,
		RotateCcw,
		ShieldCheck,
		Terminal,
		Wrench,
		X
	} from '@lucide/svelte';
	import { ApiError, api } from '../api/client';
	import type { AuditReport, DriftReport, VerifyCheck, VerifyEndpointReport } from '../api/types';
	import type { WorkspaceState } from '../state/workspace.svelte';
	import { errorMessage, prettyJson, timeAgo } from '../utils/format';
	import ConfirmDialog from './ConfirmDialog.svelte';
	import CopyButton from './CopyButton.svelte';
	import MethodBadge from './MethodBadge.svelte';
	import ProvenanceBadge from './ProvenanceBadge.svelte';

	interface Props {
		ws: WorkspaceState;
		open?: boolean;
	}
	let { ws, open = $bindable(false) }: Props = $props();

	const mcpTools = [
		{ name: 'describe_api', hint: 'read-only', text: 'Resources, fields, endpoints, auth, and row counts.' },
		{ name: 'list_records', hint: 'read-only', text: 'List one resource with page, limit, search, sort, and typed filters.' },
		{ name: 'get_record', hint: 'read-only', text: 'Fetch one record by primary key.' },
		{ name: 'create_record', hint: 'writes sandbox', text: 'Create a record; the server assigns the key.' },
		{ name: 'update_record', hint: 'writes sandbox', text: 'Partially update a record.' },
		{ name: 'delete_record', hint: 'destructive', text: 'Delete a record; refused when others reference it.' },
		{ name: 'reset_sandbox', hint: 'destructive', text: 'Restore every table to the seed rows.' }
	];

	// Verify Real Backend
	let targetUrl = $state('');
	let includeWrites = $state(false);
	let authHeader = $state('');
	let verifying = $state(false);
	let verifyError = $state<string | null>(null);
	let report = $state<DriftReport | null>(null);
	let expanded = $state<Record<string, boolean>>({});

	// Agent-Readiness Audit
	let audit = $state<AuditReport | null>(null);
	let auditLoading = $state(false);
	let auditError = $state<string | null>(null);

	// Rollback confirmation
	let pendingRollback = $state<number | null>(null);
	let rollingBack = $state(false);

	const mcpUrl = $derived(ws.urls?.mcp_url ?? '');
	const mcpConfig = $derived(
		JSON.stringify(
			{
				mcpServers: {
					[`mocksmith-${ws.projectId}`]: { type: 'http', url: mcpUrl }
				}
			},
			null,
			2
		)
	);
	const mcpCommand = $derived(`claude mcp add --transport http mocksmith-${ws.projectId} ${mcpUrl}`);

	$effect(() => {
		if (open && !audit && !auditLoading && !auditError) void loadAudit();
	});

	async function loadAudit(): Promise<void> {
		auditLoading = true;
		auditError = null;
		try {
			audit = await api.agentReadiness(ws.projectId);
		} catch (err) {
			auditError = errorMessage(err);
		} finally {
			auditLoading = false;
		}
	}

	async function runVerify(): Promise<void> {
		if (verifying) return;
		verifyError = null;
		if (!targetUrl.trim()) {
			verifyError = 'Enter the base URL of the backend you want to verify.';
			return;
		}
		verifying = true;
		report = null;
		expanded = {};
		try {
			report = await api.verifyBackend(ws.projectId, {
				target_base_url: targetUrl.trim(),
				include_writes: includeWrites,
				auth_header: authHeader.trim() || null
			});
		} catch (err) {
			if (err instanceof ApiError) {
				const details = err.errors.map((item) => item.message).join(' ');
				verifyError = details ? `${err.detail}: ${details}` : err.detail;
			} else {
				verifyError = errorMessage(err);
			}
		} finally {
			verifying = false;
		}
	}

	function toggleExpanded(id: string): void {
		expanded = { ...expanded, [id]: !expanded[id] };
	}

	function resultTone(result: string): string {
		switch (result) {
			case 'pass':
				return 'bg-ok-tint text-ok';
			case 'drift':
			case 'error':
				return 'bg-err-tint text-err';
			case 'skip':
				return 'bg-elevated text-ink-2';
			default:
				return 'bg-info-tint text-info';
		}
	}

	function checkTone(result: VerifyCheck['result']): string {
		switch (result) {
			case 'pass':
				return 'text-ok';
			case 'drift':
			case 'error':
				return 'text-err';
			case 'info':
				return 'text-info';
			default:
				return 'text-ink-3';
		}
	}

	function endpointResultBadge(endpoint: VerifyEndpointReport): string {
		return endpoint.result.toUpperCase();
	}

	async function confirmRollback(): Promise<void> {
		if (pendingRollback === null) return;
		rollingBack = true;
		await ws.rollback(pendingRollback);
		rollingBack = false;
		pendingRollback = null;
	}

	function onKeydown(event: KeyboardEvent): void {
		if (event.key === 'Escape' && open && pendingRollback === null) open = false;
	}
</script>

<svelte:window onkeydown={onKeydown} />

<!-- Backdrop -->
<div
	class="fixed inset-0 z-30 bg-black/30 transition-opacity duration-200 {open
		? 'opacity-100'
		: 'pointer-events-none opacity-0'}"
	aria-hidden="true"
	onclick={() => (open = false)}
></div>

<aside
	class="fixed inset-y-0 right-0 z-40 flex w-[480px] max-w-full flex-col border-l border-line bg-surface shadow-2xl transition-transform duration-200 ease-[var(--ease-out-quint)] {open
		? 'translate-x-0'
		: 'translate-x-full'}"
	aria-label="Pro Tools"
	aria-hidden={!open}
>
	<div class="flex h-14 shrink-0 items-center justify-between border-b border-line px-4">
		<h2 class="inline-flex items-center gap-2 text-[15px] font-medium">
			<Wrench size={16} class="text-ink-3" /> Pro Tools
		</h2>
		<button
			type="button"
			class="inline-flex h-8 w-8 items-center justify-center rounded-lg text-ink-3 transition-colors hover:bg-elevated hover:text-ink"
			onclick={() => (open = false)}
			aria-label="Close Pro Tools"
		>
			<X size={16} />
		</button>
	</div>

	<div class="min-h-0 flex-1 space-y-5 overflow-y-auto p-4">
		<!-- Verify Real Backend -->
		<section class="rounded-xl border border-line bg-canvas p-4" aria-labelledby="verify-heading">
			<h3 id="verify-heading" class="inline-flex items-center gap-1.5 text-[13px] font-medium">
				<ShieldCheck size={14} class="text-ink-3" /> Verify real backend
			</h3>
			<p class="mt-1 text-[12px] leading-5 text-ink-2">
				Replays this API design against a staging or local backend and reports PASS or DRIFT per
				endpoint and field. Read-only by default.
			</p>
			<div class="mt-3 space-y-2.5">
				<div>
					<label for="verify-target" class="text-[12px] font-medium text-ink-2">Target base URL</label>
					<input
						id="verify-target"
						type="url"
						bind:value={targetUrl}
						placeholder="https://staging.example.com/api"
						class="mt-1 h-9 w-full rounded-lg border border-line bg-surface px-2.5 font-mono text-[12px] text-ink placeholder:text-ink-3"
					/>
				</div>
				<div>
					<label for="verify-auth" class="text-[12px] font-medium text-ink-2">
						Authorization header <span class="font-normal text-ink-3">(optional, used for this run only)</span>
					</label>
					<input
						id="verify-auth"
						type="text"
						bind:value={authHeader}
						placeholder="Bearer eyJ…"
						autocomplete="off"
						class="mt-1 h-9 w-full rounded-lg border border-line bg-surface px-2.5 font-mono text-[12px] text-ink placeholder:text-ink-3"
					/>
				</div>
				<label class="flex cursor-pointer items-start gap-2 text-[12px] text-ink-2">
					<input type="checkbox" bind:checked={includeWrites} class="mt-0.5 h-3.5 w-3.5 accent-[var(--ms-accent)]" />
					<span>
						Include write requests
						<span class="block text-[11px] text-ink-3">
							Sends POST, PUT, PATCH, and DELETE requests. Records created by the run are deleted afterwards.
						</span>
					</span>
				</label>
				<button
					type="button"
					class="inline-flex h-9 items-center gap-2 rounded-lg bg-primary px-3.5 text-[13px] font-medium text-on-primary transition-opacity hover:opacity-90 disabled:opacity-50"
					onclick={() => void runVerify()}
					disabled={verifying}
				>
					{#if verifying}
						<LoaderCircle size={14} class="animate-spin" />
					{:else}
						<Play size={14} />
					{/if}
					{verifying ? 'Verifying…' : 'Run verification'}
				</button>
				{#if verifying && ws.verifyProgress}
					<div class="rounded-lg border border-line bg-surface px-3 py-2">
						<p class="font-mono text-[11px] tabular-nums text-ink-2">
							{ws.verifyProgress.done} of {ws.verifyProgress.total} · {ws.verifyProgress.endpoint}
						</p>
						<div class="mt-1.5 h-1 overflow-hidden rounded-full bg-elevated">
							<div
								class="h-full rounded-full bg-accent transition-[width] duration-200"
								style="width: {ws.verifyProgress.total > 0
									? Math.round((ws.verifyProgress.done / ws.verifyProgress.total) * 100)
									: 0}%"
							></div>
						</div>
					</div>
				{/if}
				{#if verifyError}
					<div class="rounded-lg border border-err/40 bg-err-tint px-3 py-2 text-[12px] text-err" role="alert">
						{verifyError}
					</div>
				{/if}
				{#if report}
					<div class="space-y-3">
						<div class="flex flex-wrap items-center gap-1.5 text-[11px]">
							<span class="rounded-[4px] bg-ok-tint px-2 py-0.5 font-mono font-medium text-ok">{report.summary.pass} PASS</span>
							<span class="rounded-[4px] bg-err-tint px-2 py-0.5 font-mono font-medium text-err">{report.summary.drift} DRIFT</span>
							<span class="rounded-[4px] bg-elevated px-2 py-0.5 font-mono font-medium text-ink-2">{report.summary.skip} SKIP</span>
							<span class="rounded-[4px] bg-elevated px-2 py-0.5 font-mono font-medium text-ink-2">{report.summary.error} ERROR</span>
							<span class="ml-auto font-mono tabular-nums text-ink-3">{report.duration_ms} ms</span>
						</div>
						<ul class="space-y-1">
							{#each report.endpoints as endpoint (endpoint.endpoint_id)}
								<li class="rounded-lg border border-line bg-surface">
									<button
										type="button"
										class="flex w-full items-center gap-2 px-2.5 py-2 text-left"
										onclick={() => toggleExpanded(endpoint.endpoint_id)}
										aria-expanded={expanded[endpoint.endpoint_id] ?? false}
									>
										{#if expanded[endpoint.endpoint_id]}
											<ChevronDown size={13} class="shrink-0 text-ink-3" />
										{:else}
											<ChevronRight size={13} class="shrink-0 text-ink-3" />
										{/if}
										<MethodBadge method={endpoint.method} />
										<span class="min-w-0 flex-1 truncate font-mono text-[12px] text-ink">{endpoint.path}</span>
										<span class="rounded-[4px] px-1.5 py-0.5 font-mono text-[10px] font-medium {resultTone(endpoint.result)}">
											{endpointResultBadge(endpoint)}
										</span>
									</button>
									{#if expanded[endpoint.endpoint_id]}
										<ul class="space-y-1 border-t border-line px-2.5 py-2">
											{#each endpoint.checks as check, index (index)}
												<li class="grid grid-cols-[1fr_auto] gap-x-2 text-[11px]">
													<div class="min-w-0">
														<span class="font-mono text-ink-2">{check.check}</span>
														{#if check.field}
															<span class="font-mono text-ink"> · {check.field}</span>
														{/if}
														{#if check.expected !== undefined || check.actual !== undefined}
															<span class="block font-mono text-ink-3">
																expected {check.expected ?? '—'} · actual {check.actual ?? '—'}
															</span>
														{/if}
														{#if check.note}
															<span class="block text-ink-3">{check.note}</span>
														{/if}
													</div>
													<span class="font-mono font-medium uppercase {checkTone(check.result)}">{check.result}</span>
												</li>
											{/each}
										</ul>
									{/if}
								</li>
							{/each}
						</ul>
					</div>
				{/if}
			</div>
		</section>

		<!-- MCP sandbox -->
		<section class="rounded-xl border border-line bg-canvas p-4" aria-labelledby="mcp-heading">
			<h3 id="mcp-heading" class="inline-flex items-center gap-1.5 text-[13px] font-medium">
				<Terminal size={14} class="text-ink-3" /> MCP sandbox
			</h3>
			<p class="mt-1 text-[12px] leading-5 text-ink-2">
				Point an AI agent at this URL to read and write sandbox records. Sandbox data only; anyone
				with the project ID can call it.
			</p>
			<div class="mt-3 space-y-2.5">
				<div>
					<div class="flex items-center justify-between">
						<span class="text-[12px] font-medium text-ink-2">Client config</span>
						<CopyButton text={mcpConfig} label="Copy config" title="Copy MCP client config" />
					</div>
					<pre class="mt-1 max-h-40 overflow-auto rounded-lg border border-line bg-surface px-2.5 py-2 font-mono text-[11px] leading-5 text-ink">{mcpConfig}</pre>
				</div>
				<div>
					<div class="flex items-center justify-between">
						<span class="text-[12px] font-medium text-ink-2">Claude Code</span>
						<CopyButton text={mcpCommand} label="Copy command" title="Copy Claude Code command" />
					</div>
					<pre class="mt-1 overflow-auto rounded-lg border border-line bg-surface px-2.5 py-2 font-mono text-[11px] leading-5 text-ink">{mcpCommand}</pre>
				</div>
				<ul class="space-y-1">
					{#each mcpTools as tool (tool.name)}
						<li class="flex items-baseline gap-2 text-[12px]">
							<span class="shrink-0 font-mono text-ink">{tool.name}</span>
							<span class="shrink-0 rounded-[4px] bg-elevated px-1.5 py-0.5 text-[10px] text-ink-2">{tool.hint}</span>
							<span class="text-[11px] text-ink-3">{tool.text}</span>
						</li>
					{/each}
				</ul>
			</div>
		</section>

		<!-- Agent-Readiness Audit -->
		<section class="rounded-xl border border-line bg-canvas p-4" aria-labelledby="audit-heading">
			<div class="flex items-center justify-between">
				<h3 id="audit-heading" class="text-[13px] font-medium">Agent-Readiness Audit</h3>
				<button
					type="button"
					class="inline-flex h-7 items-center gap-1.5 rounded-lg border border-line px-2 text-[12px] text-ink-2 hover:bg-elevated hover:text-ink disabled:opacity-50"
					onclick={() => void loadAudit()}
					disabled={auditLoading}
				>
					{#if auditLoading}<LoaderCircle size={12} class="animate-spin" />{/if}
					Refresh
				</button>
			</div>
			{#if auditError}
				<div class="mt-2 rounded-lg border border-err/40 bg-err-tint px-3 py-2 text-[12px] text-err" role="alert">
					{auditError}
				</div>
			{:else if auditLoading && !audit}
				<div class="mt-3 space-y-2">
					<div class="h-10 w-24 animate-pulse rounded-lg bg-elevated"></div>
					<div class="h-6 animate-pulse rounded-lg bg-elevated"></div>
					<div class="h-6 animate-pulse rounded-lg bg-elevated"></div>
				</div>
			{:else if audit}
				<div class="mt-2 flex items-end gap-2">
					<span class="text-[32px] leading-9 font-medium tabular-nums">{audit.score}</span>
					<span class="pb-1 text-[12px] text-ink-3">/ 100</span>
				</div>
				<ul class="mt-3 space-y-2">
					{#each audit.checks as check (check.id)}
						<li>
							<div class="flex items-center justify-between gap-2 text-[12px]">
								<span class="font-mono text-ink-2">{check.id}</span>
								<span class="font-mono text-[11px] tabular-nums text-ink-3">
									{check.points}/{check.weight} · {check.passed}/{check.total}
								</span>
							</div>
							<div class="mt-1 h-1 overflow-hidden rounded-full bg-elevated">
								<div
									class="h-full rounded-full {check.points >= check.weight ? 'bg-ok' : 'bg-warn'}"
									style="width: {check.weight > 0 ? Math.round((check.points / check.weight) * 100) : 0}%"
								></div>
							</div>
							{#if check.findings.length > 0}
								<details class="mt-1">
									<summary class="cursor-pointer text-[11px] text-ink-3 hover:text-ink-2">
										{check.findings.length} finding{check.findings.length === 1 ? '' : 's'}
									</summary>
									<ul class="mt-1 space-y-1">
										{#each check.findings as finding (finding.target)}
											<li class="text-[11px] leading-4">
												<span class="font-mono text-ink-2">{finding.target}</span>
												<span class="text-ink-3"> · {finding.message}. {finding.fix}.</span>
											</li>
										{/each}
									</ul>
								</details>
							{/if}
						</li>
					{/each}
				</ul>
			{/if}
		</section>

		<!-- Versions and raw design -->
		<section class="rounded-xl border border-line bg-canvas p-4" aria-labelledby="versions-heading">
			<h3 id="versions-heading" class="text-[13px] font-medium">Version history</h3>
			<ul class="mt-2 space-y-1.5">
				{#each ws.versions as version (version.version)}
					<li class="flex items-start justify-between gap-2 rounded-lg border border-line bg-surface px-2.5 py-2">
						<div class="min-w-0">
							<p class="font-mono text-[12px] text-ink">
								v{version.version}
								<span class="text-ink-3">· {version.created_by.replace('_', ' ')} · {timeAgo(version.created_at)}</span>
							</p>
							<p class="truncate text-[11px] text-ink-2" title={version.change_summary}>
								{version.change_summary || 'No summary'}
							</p>
						</div>
						{#if ws.project && version.version !== ws.project.current_version}
							<button
								type="button"
								class="inline-flex h-7 shrink-0 items-center gap-1 rounded-lg border border-line px-2 text-[11px] text-ink-2 transition-colors hover:bg-elevated hover:text-ink"
								onclick={() => (pendingRollback = version.version)}
							>
								<RotateCcw size={12} /> Rollback
							</button>
						{:else if ws.project && version.version === ws.project.current_version}
							<span class="shrink-0 rounded-[4px] bg-ok-tint px-1.5 py-0.5 text-[10px] font-medium text-ok">current</span>
						{/if}
					</li>
				{/each}
			</ul>
			<details class="mt-3">
				<summary class="cursor-pointer text-[12px] font-medium text-ink-2 hover:text-ink">
					Raw API design (read-only)
				</summary>
				<div class="mt-2 flex justify-end">
					<CopyButton text={prettyJson(ws.blueprint)} label="Copy JSON" title="Copy API design JSON" />
				</div>
				<pre class="mt-1.5 max-h-72 overflow-auto rounded-lg border border-line bg-surface px-2.5 py-2 font-mono text-[11px] leading-4 text-ink-2">{prettyJson(ws.blueprint)}</pre>
			</details>
			<p class="mt-3 flex items-center gap-1.5 text-[11px] text-ink-3">
				<ProvenanceBadge provenance="schema_verified" /> parsed deterministically
				<ProvenanceBadge provenance="ai_inferred" /> suggested by AI, review before use
			</p>
		</section>
	</div>
</aside>

<ConfirmDialog
	open={pendingRollback !== null}
	title={`Roll back to v${pendingRollback ?? ''}?`}
	description={`This creates a new version copying v${pendingRollback ?? ''}. Current data is kept; fields that do not exist in v${pendingRollback ?? ''} are hidden until you roll forward.`}
	confirmLabel="Roll back"
	danger
	busy={rollingBack}
	onconfirm={() => void confirmRollback()}
	onclose={() => {
		if (!rollingBack) pendingRollback = null;
	}}
/>
