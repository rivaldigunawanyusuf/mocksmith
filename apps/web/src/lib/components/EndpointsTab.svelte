<script lang="ts">
	import {
		ArrowLeft,
		ChevronRight,
		ClockArrowUp,
		Copy,
		KeyRound,
		LoaderCircle,
		Lock,
		Play,
		ShieldCheck
	} from '@lucide/svelte';
	import { ApiError, api } from '../api/client';
	import type { Endpoint, EndpointChaos, Resource } from '../api/types';
	import type { WorkspaceState } from '../state/workspace.svelte';
	import { toasts } from '../state/toast.svelte';
	import {
		errorMessage,
		exampleBody,
		exampleValueForField,
		formatMs
	} from '../utils/format';
	import { buildSnippet, type SnippetKind } from '../utils/snippets';
	import CopyButton from './CopyButton.svelte';
	import MethodBadge from './MethodBadge.svelte';
	import ProvenanceBadge from './ProvenanceBadge.svelte';
	import StatusBadge from './StatusBadge.svelte';

	interface Props {
		ws: WorkspaceState;
		focusEndpoint?: string | null;
	}
	let { ws, focusEndpoint = null }: Props = $props();

	interface TestResult {
		status: number;
		ms: number;
		size: number;
		body: string;
		simulated: number | null;
		contentType: string;
		ok: boolean;
	}

	interface TestToken {
		token: string;
		expiresAt: number;
		user: Record<string, unknown>;
	}

	let selectedId = $state<string | null>(null);
	let busyEndpoint = $state<string | null>(null);
	let snippetKind = $state<SnippetKind>('fetch');
	let pathParams = $state<Record<string, string>>({});
	let bodyText = $state('');
	let bodyError = $state<string | null>(null);
	let testing = $state(false);
	let testResult = $state<TestResult | null>(null);
	let testError = $state<string | null>(null);
	let token = $state<TestToken | null>(null);
	let tokenBusy = $state(false);
	let tokenError = $state<string | null>(null);
	let needsDemoUser = $state(false);
	let now = $state(Date.now());

	const blueprint = $derived(ws.blueprint);
	const endpoints = $derived(blueprint?.endpoints ?? []);

	const groups = $derived.by(() => {
		const list: { key: string; label: string; endpoints: Endpoint[] }[] = [];
		if (!blueprint) return list;
		for (const resource of blueprint.resources) {
			const items = endpoints.filter((endpoint) => endpoint.resource === resource.name);
			if (items.length > 0) list.push({ key: resource.name, label: resource.label, endpoints: items });
		}
		const custom = endpoints.filter(
			(endpoint) =>
				!endpoint.resource || !blueprint.resources.some((resource) => resource.name === endpoint.resource)
		);
		if (custom.length > 0) list.push({ key: 'custom', label: 'Custom', endpoints: custom });
		return list;
	});

	const selected = $derived(endpoints.find((endpoint) => endpoint.id === selectedId) ?? null);
	const selectedResource: Resource | undefined = $derived(
		selected?.resource ? blueprint?.resources.find((resource) => resource.name === selected.resource) : undefined
	);
	const activeChaosCount = $derived(
		Object.values(ws.chaos).filter(
			(chaos) => chaos.require_auth || chaos.delay_ms > 0 || chaos.force_status !== null
		).length
	);
	const chaosFor = $derived<EndpointChaos>(
		selected
			? (ws.chaos[selected.id] ?? { require_auth: false, delay_ms: 0, force_status: null })
			: { require_auth: false, delay_ms: 0, force_status: null }
	);
	const pathParamNames = $derived.by(() => {
		if (!selected) return [];
		return [...selected.path.matchAll(/\{([^}]+)\}/g)].map((match) => match[1]);
	});
	const supportsBody = $derived(
		selected ? ['POST', 'PUT', 'PATCH'].includes(selected.method) : false
	);

	$effect(() => {
		if (!selectedId && endpoints.length > 0) selectedId = endpoints[0].id;
		if (selectedId && endpoints.length > 0 && !endpoints.some((e) => e.id === selectedId)) {
			selectedId = endpoints[0].id;
		}
	});

	$effect(() => {
		if (focusEndpoint && endpoints.some((endpoint) => endpoint.id === focusEndpoint)) {
			selectedId = focusEndpoint;
		}
	});

	// Reset per-endpoint test state when the selection changes.
	$effect(() => {
		const endpoint = selected;
		const resource = selectedResource;
		const blueprintValue = blueprint;
		if (!endpoint) return;
		testResult = null;
		testError = null;
		bodyError = null;
		const params: Record<string, string> = {};
		for (const name of endpoint.path.matchAll(/\{([^}]+)\}/g)) {
			const param = name[1];
			let value = '1';
			if (resource && param === resource.primary_key) {
				const seedKey = resource.seed[0]?.[resource.primary_key];
				value = seedKey === undefined ? (resource.id_strategy === 'uuid' ? '00000000-0000-7000-8000-000000000001' : '1') : String(seedKey);
			}
			params[param] = value;
		}
		pathParams = params;
		if (['POST', 'PUT', 'PATCH'].includes(endpoint.method) && resource && blueprintValue) {
			const mode = endpoint.action === 'update' ? 'update' : 'create';
			const example = exampleBody(resource, blueprintValue, mode);
			bodyText = example ? JSON.stringify(example, null, 2) : '';
		} else {
			bodyText = '';
		}
	});

	// Token expiry countdown.
	$effect(() => {
		if (!token) return;
		const timer = window.setInterval(() => {
			now = Date.now();
		}, 1000);
		return () => window.clearInterval(timer);
	});

	const resolvedPath = $derived.by(() => {
		if (!selected) return '';
		return selected.path.replace(/\{([^}]+)\}/g, (_match, name: string) => encodeURIComponent(pathParams[name] ?? '1'));
	});
	const requestUrl = $derived(ws.urls ? `${ws.urls.base_url}${resolvedPath}` : '');

	const parsedBody = $derived.by<Record<string, unknown> | undefined>(() => {
		if (!supportsBody || !bodyText.trim()) return undefined;
		try {
			const value = JSON.parse(bodyText) as unknown;
			return typeof value === 'object' && value !== null ? (value as Record<string, unknown>) : undefined;
		} catch {
			return undefined;
		}
	});

	const snippet = $derived.by(() => {
		if (!selected) return '';
		return buildSnippet(snippetKind, {
			endpoint: selected,
			url: requestUrl,
			body: parsedBody,
			token: token?.token ?? null
		});
	});

	const tokenSecondsLeft = $derived(token ? Math.max(0, Math.floor((token.expiresAt - now) / 1000)) : 0);

	function tokenCountdown(seconds: number): string {
		const minutes = Math.floor(seconds / 60);
		const rest = seconds % 60;
		return `${minutes}m ${String(rest).padStart(2, '0')}s`;
	}

	function hasChaos(endpointId: string): boolean {
		const chaos = ws.chaos[endpointId];
		return Boolean(chaos && (chaos.require_auth || chaos.delay_ms > 0 || chaos.force_status !== null));
	}

	async function updateChaos(endpoint: Endpoint, patch: Partial<EndpointChaos>): Promise<void> {
		const current = ws.chaos[endpoint.id] ?? { require_auth: false, delay_ms: 0, force_status: null };
		busyEndpoint = endpoint.id;
		await ws.updateChaos(endpoint.id, { ...current, ...patch });
		busyEndpoint = null;
	}

	async function getToken(): Promise<void> {
		tokenBusy = true;
		tokenError = null;
		needsDemoUser = false;
		try {
			const result = await api.testToken(ws.projectId);
			token = {
				token: result.token,
				expiresAt: new Date(result.expires_at).getTime(),
				user: result.user
			};
			now = Date.now();
		} catch (err) {
			if (err instanceof ApiError && err.status === 404) {
				needsDemoUser = true;
				tokenError = 'No demo user exists yet. Create one to test protected endpoints.';
			} else {
				tokenError = errorMessage(err);
			}
		} finally {
			tokenBusy = false;
		}
	}

	async function createDemoUser(): Promise<void> {
		tokenBusy = true;
		tokenError = null;
		try {
			await api.registerDemoUser(ws.projectId);
			needsDemoUser = false;
			tokenBusy = false;
			await getToken();
		} catch (err) {
			tokenBusy = false;
			tokenError = errorMessage(err);
		}
	}

	async function runTest(): Promise<void> {
		if (!selected || !ws.urls || testing) return;
		bodyError = null;
		let body: string | undefined;
		if (supportsBody && bodyText.trim()) {
			try {
				JSON.parse(bodyText);
				body = bodyText;
			} catch {
				bodyError = 'Request body must be valid JSON.';
				return;
			}
		}
		testing = true;
		testError = null;
		testResult = null;
		const headers: Record<string, string> = {};
		if (body !== undefined) headers['content-type'] = 'application/json';
		if (token?.token && blueprint?.auth.enabled) headers['authorization'] = `Bearer ${token.token}`;
		const started = performance.now();
		try {
			const response = await fetch(requestUrl, {
				method: selected.method,
				headers,
				body
			});
			const elapsed = performance.now() - started;
			const text = await response.text();
			let formatted = text;
			try {
				formatted = JSON.stringify(JSON.parse(text), null, 2);
			} catch {
				// Plain text response; keep as is.
			}
			const simulatedHeader = response.headers.get('x-mocksmith-simulated-delay-ms');
			testResult = {
				status: response.status,
				ms: elapsed,
				size: new Blob([text]).size,
				body: formatted || '(empty response)',
				simulated: simulatedHeader ? Number(simulatedHeader) : null,
				contentType: response.headers.get('content-type') ?? '',
				ok: response.ok
			};
		} catch (err) {
			testError = `Request failed: ${errorMessage(err)}. Check that the server is reachable at ${ws.urls.base_url}.`;
		} finally {
			testing = false;
		}
	}

	function fieldHint(resource: Resource, name: string): string {
		const field = resource.fields.find((item) => item.name === name);
		if (!field) return 'value';
		return field.type;
	}

	function exampleFor(resource: Resource, name: string): string {
		const field = resource.fields.find((item) => item.name === name);
		if (!field || !blueprint) return '1';
		return String(exampleValueForField(field, blueprint));
	}

	async function copyText(text: string): Promise<void> {
		try {
			await navigator.clipboard.writeText(text);
			toasts.push('Copied to clipboard', { tone: 'ok' });
		} catch {
			toasts.push('Could not copy to clipboard', { tone: 'err' });
		}
	}
</script>

<div class="flex h-full min-h-0">
	<!-- Endpoint list -->
	<aside
		class="flex w-[320px] shrink-0 flex-col border-r border-line bg-surface {selectedId
			? 'max-md:hidden'
			: ''}"
	>
		{#if activeChaosCount > 0}
			<div
				class="flex items-center justify-between gap-2 border-b border-line bg-warn-tint px-3 py-2 text-[12px] text-warn"
			>
				<span class="inline-flex items-center gap-1.5 font-medium">
					<span class="h-1.5 w-1.5 rounded-full bg-warn"></span>
					{activeChaosCount} chaos rule{activeChaosCount === 1 ? '' : 's'} active
				</span>
				<button
					type="button"
					class="rounded px-1.5 py-0.5 font-medium underline-offset-2 hover:underline"
					onclick={() => void ws.clearChaos()}
				>
					Clear all
				</button>
			</div>
		{/if}
		<div class="min-h-0 flex-1 overflow-y-auto p-2">
			{#each groups as group (group.key)}
				<p class="px-2 pt-2 pb-1 text-[11px] font-medium tracking-wide text-ink-3 uppercase">
					{group.label}
				</p>
				<ul class="space-y-0.5">
					{#each group.endpoints as endpoint (endpoint.id)}
						<li>
							<button
								type="button"
								class="flex w-full items-center gap-2 rounded-lg px-2 py-1.5 text-left transition-colors {endpoint.id ===
								selectedId
									? 'bg-elevated text-ink'
									: 'text-ink-2 hover:bg-elevated hover:text-ink'}"
								onclick={() => (selectedId = endpoint.id)}
								aria-current={endpoint.id === selectedId}
							>
								<MethodBadge method={endpoint.method} />
								<span class="min-w-0 flex-1 truncate font-mono text-[12px]">{endpoint.path}</span>
								{#if endpoint.auth_required}
									<Lock size={12} class="shrink-0 text-ink-3" />
								{/if}
								{#if hasChaos(endpoint.id)}
									<span class="h-1.5 w-1.5 shrink-0 rounded-full bg-warn" title="Chaos active"></span>
								{/if}
								<ChevronRight size={13} class="shrink-0 text-ink-3" />
							</button>
						</li>
					{/each}
				</ul>
			{/each}
		</div>
	</aside>

	<!-- Endpoint detail -->
	<section class="min-w-0 flex-1 overflow-y-auto {selectedId ? '' : 'max-md:hidden'}">
		{#if selected}
			<div class="mx-auto max-w-[860px] space-y-4 p-4 sm:p-5">
				<div class="flex items-center gap-2 md:hidden">
					<button
						type="button"
						class="inline-flex h-8 items-center gap-1.5 rounded-lg border border-line px-2.5 text-[13px] text-ink-2"
						onclick={() => (selectedId = null)}
					>
						<ArrowLeft size={14} /> Endpoints
					</button>
				</div>

				<header class="rounded-xl border border-line bg-surface p-4">
					<div class="flex flex-wrap items-center gap-2">
						<MethodBadge method={selected.method} />
						<code class="font-mono text-[13px] text-ink">{selected.path}</code>
						<ProvenanceBadge provenance={selected.provenance} />
						{#if selected.auth_required}
							<span class="inline-flex items-center gap-1 rounded-[4px] bg-elevated px-2 py-0.5 text-[11px] text-ink-2">
								<Lock size={11} /> Auth required
							</span>
						{/if}
						{#if hasChaos(selected.id)}
							<span class="rounded-[4px] bg-warn-tint px-2 py-0.5 text-[11px] text-warn">Chaos active</span>
						{/if}
					</div>
					<p class="mt-2 text-[13px] leading-5 text-ink-2">{selected.summary}</p>
					<p class="mt-1 font-mono text-[11px] text-ink-3">{selected.id}</p>
				</header>

				<!-- Test Live -->
				<section class="rounded-xl border border-line bg-surface" aria-labelledby="test-live-heading">
					<div class="flex items-center justify-between border-b border-line px-4 py-2.5">
						<h2 id="test-live-heading" class="text-[13px] font-medium">Test Live</h2>
						<span class="font-mono text-[11px] text-ink-3">{selected.method} {requestUrl || '…'}</span>
					</div>
					<div class="space-y-3 p-4">
						{#if pathParamNames.length > 0}
							<div class="flex flex-wrap gap-2">
								{#each pathParamNames as name (name)}
									<label class="flex items-center gap-1.5 text-[12px] text-ink-2">
										<span class="font-mono">{name}</span>
										<input
											class="h-8 w-28 rounded-lg border border-line bg-canvas px-2 font-mono text-[12px] text-ink"
											bind:value={pathParams[name]}
											placeholder={selectedResource ? exampleFor(selectedResource, name) : '1'}
										/>
									</label>
								{/each}
							</div>
						{/if}

						{#if supportsBody}
							<div>
								<label for="test-body" class="text-[12px] font-medium text-ink-2">
									Request body (JSON)
								</label>
								<textarea
									id="test-body"
									rows="6"
									spellcheck="false"
									class="mt-1 w-full rounded-lg border border-line bg-canvas px-3 py-2 font-mono text-[12px] leading-5 text-ink placeholder:text-ink-3"
									bind:value={bodyText}
									placeholder="JSON object"
								></textarea>
								{#if bodyError}
									<p class="mt-1 text-[12px] text-err" role="alert">{bodyError}</p>
								{/if}
							</div>
						{/if}

						{#if blueprint?.auth.enabled}
							<div class="rounded-lg border border-line bg-elevated/60 p-3">
								<div class="flex flex-wrap items-center justify-between gap-2">
									<p class="inline-flex items-center gap-1.5 text-[12px] font-medium text-ink-2">
										<KeyRound size={13} /> Test token
									</p>
									<div class="flex items-center gap-2">
										{#if token}
											<span class="font-mono text-[11px] tabular-nums text-ink-3">
												{tokenSecondsLeft > 0 ? `expires in ${tokenCountdown(tokenSecondsLeft)}` : 'expired'}
											</span>
											<CopyButton text={token.token} label="Copy token" title="Copy test token" />
										{/if}
										<button
											type="button"
											class="inline-flex h-8 items-center gap-1.5 rounded-lg border border-line bg-surface px-2.5 text-[12px] text-ink-2 transition-colors hover:bg-elevated hover:text-ink disabled:opacity-50"
											onclick={() => void getToken()}
											disabled={tokenBusy}
										>
											{#if tokenBusy}<LoaderCircle size={13} class="animate-spin" />{/if}
											{token ? 'Refresh token' : 'Get test token'}
										</button>
									</div>
								</div>
								{#if token}
									<p class="mt-1.5 truncate font-mono text-[11px] text-ink-3">
										{token.token.slice(0, 18)}… · user {String(token.user.email ?? token.user.id ?? '')}
									</p>
								{/if}
								{#if tokenError}
									<p class="mt-1.5 text-[12px] text-err" role="alert">{tokenError}</p>
									{#if needsDemoUser}
										<button
											type="button"
											class="mt-1.5 inline-flex h-8 items-center gap-1.5 rounded-lg bg-primary px-2.5 text-[12px] font-medium text-on-primary hover:opacity-90"
											onclick={() => void createDemoUser()}
										>
											Create demo user (demo@example.com)
										</button>
									{/if}
								{/if}
							</div>
						{/if}

						<div class="flex items-center gap-2">
							<button
								type="button"
								class="inline-flex h-9 items-center gap-2 rounded-lg bg-primary px-4 text-[13px] font-medium text-on-primary transition-opacity hover:opacity-90 active:scale-[0.98] disabled:opacity-50"
								onclick={() => void runTest()}
								disabled={testing || !ws.urls}
							>
								{#if testing}
									<LoaderCircle size={14} class="animate-spin" />
								{:else}
									<Play size={14} />
								{/if}
								{testing ? 'Sending…' : 'Test Live'}
							</button>
							{#if selected.auth_required && blueprint?.auth.enabled && !token}
								<span class="text-[12px] text-ink-3">Get a test token first, or expect a 401.</span>
							{/if}
						</div>

						{#if testError}
							<div class="rounded-lg border border-err/40 bg-err-tint px-3 py-2 text-[13px] text-err" role="alert">
								{testError}
							</div>
						{/if}

						{#if testResult}
							<div class="overflow-hidden rounded-lg border border-line">
								<div class="flex flex-wrap items-center gap-2 border-b border-line bg-elevated/60 px-3 py-2">
									<StatusBadge status={testResult.status} />
									<span class="font-mono text-[12px] tabular-nums text-ink-2">
										{formatMs(testResult.ms)} round trip
									</span>
									{#if testResult.simulated && testResult.simulated > 0}
										<span class="font-mono text-[11px] tabular-nums text-ink-3">
											+{testResult.simulated} ms simulated
										</span>
									{/if}
									<span class="font-mono text-[11px] tabular-nums text-ink-3">
										{testResult.size} B · {testResult.contentType || 'no content type'}
									</span>
								</div>
								<pre class="max-h-72 overflow-auto bg-canvas px-3 py-2.5 font-mono text-[12px] leading-5 text-ink">{testResult.body}</pre>
							</div>
						{/if}
					</div>
				</section>

				<!-- Chaos controls -->
				<section class="rounded-xl border border-line bg-surface" aria-labelledby="chaos-heading">
					<div class="flex items-center justify-between border-b border-line px-4 py-2.5">
						<h2 id="chaos-heading" class="inline-flex items-center gap-1.5 text-[13px] font-medium">
							<ClockArrowUp size={14} class="text-ink-3" /> Chaos controls
						</h2>
						<span class="text-[11px] text-ink-3">Applied before validation, in this order</span>
					</div>
					<div class="space-y-3.5 p-4">
						<div class="flex items-center justify-between gap-3">
							<div>
								<p class="text-[13px] font-medium">Require login (401)</p>
								<p class="text-[12px] text-ink-3">Rejects requests without a valid bearer token.</p>
							</div>
							<button
								type="button"
								role="switch"
								aria-checked={chaosFor.require_auth}
								aria-label="Require login"
								class="relative inline-flex h-5 w-9 shrink-0 items-center rounded-full transition-colors duration-150 disabled:opacity-50 {chaosFor.require_auth
									? 'bg-accent'
									: 'bg-line-control/50'}"
								onclick={() => void updateChaos(selected, { require_auth: !chaosFor.require_auth })}
								disabled={busyEndpoint === selected.id}
							>
								<span
									class="inline-block h-4 w-4 rounded-full bg-surface shadow transition-transform duration-150 {chaosFor.require_auth
										? 'translate-x-[18px]'
										: 'translate-x-0.5'}"
								></span>
							</button>
						</div>

						<div class="flex flex-wrap items-center justify-between gap-2">
							<div>
								<p class="text-[13px] font-medium">Slow response (delay)</p>
								<p class="text-[12px] text-ink-3">Holds the response before sending it.</p>
							</div>
							<div class="inline-flex rounded-lg border border-line p-0.5" role="group" aria-label="Simulated delay">
								{#each [{ label: 'Off', value: 0 }, { label: '1.5s', value: 1500 }, { label: '3s', value: 3000 }] as option (option.value)}
									<button
										type="button"
										class="h-7 rounded-md px-2.5 font-mono text-[12px] transition-colors {chaosFor.delay_ms ===
										option.value
											? 'bg-elevated font-medium text-ink'
											: 'text-ink-2 hover:text-ink'}"
										aria-pressed={chaosFor.delay_ms === option.value}
										onclick={() => void updateChaos(selected, { delay_ms: option.value })}
										disabled={busyEndpoint === selected.id}
									>
										{option.label}
									</button>
								{/each}
							</div>
						</div>

						<div class="flex flex-wrap items-center justify-between gap-2">
							<div>
								<p class="text-[13px] font-medium">Force error (422 / 500)</p>
								<p class="text-[12px] text-ink-3">Returns a failure marked with chaos: true.</p>
							</div>
							<div class="inline-flex rounded-lg border border-line p-0.5" role="group" aria-label="Forced error status">
								{#each [{ label: 'Off', value: null }, { label: '422', value: 422 }, { label: '500', value: 500 }] as option (String(option.value))}
									<button
										type="button"
										class="h-7 rounded-md px-2.5 font-mono text-[12px] transition-colors {chaosFor.force_status ===
										option.value
											? 'bg-elevated font-medium text-ink'
											: 'text-ink-2 hover:text-ink'}"
										aria-pressed={chaosFor.force_status === option.value}
										onclick={() => void updateChaos(selected, { force_status: option.value })}
										disabled={busyEndpoint === selected.id}
									>
										{option.label}
									</button>
								{/each}
							</div>
						</div>
					</div>
				</section>

				<!-- Snippets -->
				<section class="rounded-xl border border-line bg-surface" aria-labelledby="snippet-heading">
					<div class="flex items-center justify-between gap-2 border-b border-line px-4 py-2">
						<div class="flex items-center gap-1" role="tablist" aria-label="Code snippet format">
							{#each ['fetch', 'axios', 'curl'] as kind (kind)}
								<button
									type="button"
									role="tab"
									aria-selected={snippetKind === kind}
									class="h-7 rounded-md px-2.5 font-mono text-[12px] transition-colors {snippetKind ===
									kind
										? 'bg-elevated font-medium text-ink'
										: 'text-ink-2 hover:text-ink'}"
									onclick={() => (snippetKind = kind as SnippetKind)}
								>
									{kind}
								</button>
							{/each}
						</div>
						<CopyButton text={snippet} label="Copy snippet" title="Copy code snippet" />
					</div>
					<pre class="max-h-72 overflow-auto px-4 py-3 font-mono text-[12px] leading-5 text-ink">{snippet}</pre>
					<h2 id="snippet-heading" class="sr-only">Code snippets</h2>
				</section>

				<!-- Advanced disclosure (Layer 2) -->
				<details class="rounded-xl border border-line bg-surface">
					<summary class="cursor-pointer px-4 py-3 text-[13px] font-medium text-ink-2 hover:text-ink">
						Advanced: request fields and response shape
					</summary>
					<div class="border-t border-line px-4 py-3 text-[12px] text-ink-2">
						{#if selectedResource}
							<p class="mb-2">
								Response shape: <span class="font-mono">{selected.response_shape}</span> · resource
								<span class="font-mono">{selectedResource.name}</span> · primary key
								<span class="font-mono">{selectedResource.primary_key}</span>
							</p>
							<ul class="space-y-1">
								{#each selectedResource.fields as field (field.name)}
									<li class="flex flex-wrap items-baseline gap-x-2">
										<span class="font-mono text-ink">{field.name}</span>
										<span class="font-mono text-[11px] text-ink-3">
											{field.type}{field.required ? ' · required' : ''}{field.nullable ? ' · nullable' : ''}{field.read_only ? ' · read-only' : ''}{field.unique ? ' · unique' : ''}{field.references ? ` · → ${field.references.resource}.${field.references.field}` : ''}
										</span>
									</li>
								{/each}
							</ul>
							{#if selected.custom_response !== undefined && selected.custom_response !== null}
								<p class="mt-2">Custom response: <code class="font-mono">{JSON.stringify(selected.custom_response)}</code></p>
							{/if}
						{:else}
							<p>
								Custom endpoint without a backing table. Returns
								<code class="font-mono">{JSON.stringify(selected.custom_response ?? { ok: true })}</code>
								with status 200 after auth and chaos checks.
							</p>
						{/if}
						<p class="mt-2 inline-flex items-center gap-1 text-[11px] text-ink-3">
							<ShieldCheck size={12} /> Chaos and validation run on the mock router, not in this UI.
						</p>
					</div>
				</details>

				<details class="rounded-xl border border-line bg-surface">
					<summary class="cursor-pointer px-4 py-3 text-[13px] font-medium text-ink-2 hover:text-ink">
						Advanced: copy request as JSON
					</summary>
					<div class="border-t border-line px-4 py-3">
						<pre class="overflow-auto font-mono text-[12px] leading-5 text-ink-2">{JSON.stringify({ method: selected.method, url: requestUrl, headers: { ...(supportsBody ? { 'content-type': 'application/json' } : {}), ...(selected.auth_required ? { authorization: 'Bearer <token>' } : {}) }, body: parsedBody ?? null }, null, 2)}</pre>
						<button
							type="button"
							class="mt-2 inline-flex h-7 items-center gap-1.5 rounded-lg border border-line px-2 text-[12px] text-ink-2 hover:bg-elevated hover:text-ink"
							onclick={() => void copyText(requestUrl)}
						>
							<Copy size={12} /> Copy URL
						</button>
					</div>
				</details>
			</div>
		{:else}
			<div class="flex h-full items-center justify-center p-10 text-[13px] text-ink-2">
				This API has no endpoints yet.
			</div>
		{/if}
	</section>
</div>
