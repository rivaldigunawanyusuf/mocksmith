// Workspace state for one project: REST data, SSE stream, live pulse, chaos, versions.

import { ApiError, api } from '../api/client';
import type {
	BlueprintVersionEvent,
	ChaosChangedEvent,
	ChaosConfig,
	EndpointChaos,
	Project,
	ProjectBlueprint,
	ProjectView,
	RecordsChangedEvent,
	RequestLog,
	RequestLogSummary,
	RevisionOutcome,
	TrafficEvent,
	VerifyProgressEvent,
	VersionSummary
} from '../api/types';
import { toasts } from './toast.svelte';
import { errorMessage } from '../utils/format';

export type TabId = 'flow' | 'data' | 'endpoints' | 'inspector';
export type SseStatus = 'connecting' | 'open' | 'closed';

export interface Pulse {
	tone: 'ok' | 'warn' | 'err';
	nonce: number;
	startedAt: number;
	expiresAt: number;
}

export interface EndpointLive {
	status: number;
	durationMs: number;
	simulatedMs: number;
	coalesced: number;
}

const MAX_LOGS = 500;
const MAX_ANIMATING_EDGES = 12;
const PULSE_COALESCE_MS = 250;
const PULSE_MS = 1000;
const REDUCED_PULSE_MS = 1000;

export class WorkspaceState {
	projectId: string;
	loading = $state(true);
	error = $state<string | null>(null);
	errorStatus = $state<number | null>(null);
	project = $state<Project | null>(null);
	urls = $state<{ base_url: string; mcp_url: string } | null>(null);
	blueprint = $state.raw<ProjectBlueprint | null>(null);
	chaos = $state.raw<ChaosConfig>({});
	versions = $state.raw<VersionSummary[]>([]);
	logs = $state.raw<RequestLogSummary[]>([]);
	logsLoading = $state(false);
	sseStatus = $state<SseStatus>('closed');
	streamPaused = $state(false);
	pulsePaused = $state(false);
	pulses = $state.raw<Record<string, Pulse>>({});
	liveByEndpoint = $state.raw<Record<string, EndpointLive>>({});
	dataRevision = $state(0);
	verifyProgress = $state<{ done: number; total: number; endpoint: string } | null>(null);

	private source: EventSource | null = null;
	private pulseTimer: number | null = null;
	private lastPulseAt: Record<string, number> = {};
	private reducedMotion = false;

	constructor(projectId: string) {
		this.projectId = projectId;
		if (typeof window !== 'undefined') {
			this.reducedMotion = window.matchMedia('(prefers-reduced-motion: reduce)').matches;
		}
	}

	async load(): Promise<void> {
		this.loading = true;
		this.error = null;
		this.errorStatus = null;
		try {
			const view = await api.getProject(this.projectId);
			this.applyView(view);
			this.loading = false;
			this.connectEvents();
			void this.refreshVersions();
			void this.refreshLogs();
		} catch (err) {
			this.loading = false;
			this.error = errorMessage(err);
			this.errorStatus = err instanceof ApiError ? err.status : null;
		}
	}

	destroy(): void {
		this.disconnectEvents();
		if (this.pulseTimer !== null) {
			window.clearTimeout(this.pulseTimer);
			this.pulseTimer = null;
		}
	}

	private applyView(view: ProjectView): void {
		this.project = view.project;
		this.urls = view.urls;
		this.blueprint = view.blueprint;
		this.chaos = view.chaos;
	}

	async refreshProject(): Promise<void> {
		try {
			const view = await api.getProject(this.projectId);
			this.applyView(view);
		} catch (err) {
			toasts.push(`Could not refresh the project: ${errorMessage(err)}`, { tone: 'err' });
		}
	}

	async refreshVersions(): Promise<void> {
		try {
			const result = await api.listVersions(this.projectId);
			this.versions = result.versions;
		} catch {
			// Version history is supplementary; the top bar keeps the current version.
		}
	}

	async refreshLogs(): Promise<void> {
		this.logsLoading = true;
		try {
			const result = await api.listLogs(this.projectId, { limit: 200 });
			this.logs = result.logs;
		} catch {
			// Keep whatever rows we already have.
		} finally {
			this.logsLoading = false;
		}
	}

	connectEvents(): void {
		this.disconnectEvents();
		if (typeof EventSource === 'undefined') return;
		this.sseStatus = 'connecting';
		const source = new EventSource(`/api/projects/${this.projectId}/events`);
		this.source = source;
		source.onopen = () => {
			this.sseStatus = 'open';
			void this.refreshLogs();
		};
		source.onerror = () => {
			this.sseStatus = 'connecting';
		};
		source.addEventListener('hello', () => {
			this.sseStatus = 'open';
		});
		source.addEventListener('request', (event) => {
			this.onTraffic(JSON.parse((event as MessageEvent).data) as TrafficEvent);
		});
		source.addEventListener('records_changed', () => {
			this.dataRevision += 1;
		});
		source.addEventListener('seed_reset', () => {
			this.dataRevision += 1;
		});
		source.addEventListener('blueprint_version', (event) => {
			const data = JSON.parse((event as MessageEvent).data) as BlueprintVersionEvent;
			void this.refreshProject();
			void this.refreshVersions();
			this.dataRevision += 1;
			if (data.created_by !== 'ai_revision') {
				toasts.push(`Now serving v${data.version}`, { tone: 'info' });
			}
		});
		source.addEventListener('chaos_changed', (event) => {
			const data = JSON.parse((event as MessageEvent).data) as ChaosChangedEvent;
			const next: ChaosConfig = { ...this.chaos };
			if (data.chaos) next[data.endpoint_id] = data.chaos;
			else delete next[data.endpoint_id];
			this.chaos = next;
		});
		source.addEventListener('verify_progress', (event) => {
			const data = JSON.parse((event as MessageEvent).data) as VerifyProgressEvent;
			this.verifyProgress = { done: data.done, total: data.total, endpoint: data.current_endpoint_id };
		});
		source.addEventListener('lagged', () => {
			void this.refreshLogs();
		});
	}

	disconnectEvents(): void {
		if (this.source) {
			this.source.close();
			this.source = null;
		}
		this.sseStatus = 'closed';
	}

	private onTraffic(event: TrafficEvent): void {
		if (this.streamPaused) return;
		const endpointId = event.endpoint_id || null;
		if (event.log_id > 0) {
			const summary: RequestLogSummary = {
				id: event.log_id,
				received_at: event.received_at,
				method: event.method,
				path: event.path,
				endpoint_id: endpointId,
				status: event.status,
				duration_ms: event.duration_ms,
				simulated_delay_ms: event.simulated_delay_ms,
				chaos: event.chaos,
				origin: event.origin
			};
			this.logs = [summary, ...this.logs.filter((row) => row.id !== summary.id)].slice(
				0,
				MAX_LOGS
			);
		}
		if (!endpointId) return;
		const coalesced = this.nextCoalescedCount(endpointId, event);
		this.liveByEndpoint = {
			...this.liveByEndpoint,
			[endpointId]: {
				status: event.status,
				durationMs: event.duration_ms,
				simulatedMs: event.simulated_delay_ms,
				coalesced
			}
		};
		if (!this.pulsePaused) this.firePulse(event, endpointId);
	}

	private nextCoalescedCount(endpointId: string, event: TrafficEvent): number {
		const now = Date.now();
		const edges = this.edgesFor(event, endpointId);
		const previous = this.liveByEndpoint[endpointId]?.coalesced ?? 0;
		return edges.some((edgeId) => now - (this.lastPulseAt[edgeId] ?? 0) < PULSE_COALESCE_MS)
			? previous + 1
			: 0;
	}

	private edgesFor(event: TrafficEvent, endpointId: string): string[] {
		const edges: string[] = [];
		for (const screenId of event.screen_ids ?? []) edges.push(`e:${screenId}->${endpointId}`);
		if (event.resource) edges.push(`e:${endpointId}->${event.resource}`);
		return edges;
	}

	private firePulse(event: TrafficEvent, endpointId: string): void {
		// Any client or server error pulses red so failures read instantly on the map.
		const tone: Pulse['tone'] = event.status >= 400 ? 'err' : 'ok';
		const edges = this.edgesFor(event, endpointId);
		if (edges.length === 0) return;
		const now = Date.now();
		const next: Record<string, Pulse> = { ...this.pulses };
		let animating = Object.values(this.pulses).filter((pulse) => pulse.expiresAt > now).length;
		for (const edgeId of edges) {
			if (now - (this.lastPulseAt[edgeId] ?? 0) < PULSE_COALESCE_MS) continue;
			const current = next[edgeId];
			if (current && current.expiresAt > now) animating = Math.max(0, animating - 1);
			if (animating >= MAX_ANIMATING_EDGES) continue;
			const duration = this.reducedMotion ? REDUCED_PULSE_MS : PULSE_MS;
			next[edgeId] = {
				tone,
				nonce: (current?.nonce ?? 0) + 1,
				startedAt: now,
				expiresAt: now + duration
			};
			this.lastPulseAt[edgeId] = now;
			animating += 1;
		}
		this.pulses = next;
		this.schedulePulseCleanup();
	}

	private schedulePulseCleanup(): void {
		if (this.pulseTimer !== null) return;
		this.pulseTimer = window.setTimeout(() => {
			this.pulseTimer = null;
			const now = Date.now();
			const next: Record<string, Pulse> = {};
			let active = false;
			for (const [id, pulse] of Object.entries(this.pulses)) {
				if (pulse.expiresAt > now) {
					next[id] = pulse;
					active = true;
				}
			}
			this.pulses = next;
			if (active) this.schedulePulseCleanup();
		}, 150);
	}

	togglePausePulse(): void {
		this.pulsePaused = !this.pulsePaused;
		if (this.pulsePaused) this.pulses = {};
	}

	togglePauseStream(): void {
		this.streamPaused = !this.streamPaused;
		if (!this.streamPaused) void this.refreshLogs();
	}

	async fetchLogDetail(logId: number): Promise<RequestLog> {
		return api.getLog(this.projectId, logId);
	}

	async updateChaos(endpointId: string, chaos: EndpointChaos): Promise<void> {
		try {
			const result = await api.setChaos(this.projectId, endpointId, chaos);
			const next: ChaosConfig = { ...this.chaos };
			if (result.chaos) next[endpointId] = result.chaos;
			else delete next[endpointId];
			this.chaos = next;
		} catch (err) {
			toasts.push(`Could not update chaos: ${errorMessage(err)}`, { tone: 'err' });
		}
	}

	async clearChaos(): Promise<void> {
		try {
			await api.clearChaos(this.projectId);
			this.chaos = {};
			toasts.push('Chaos rules cleared', { tone: 'ok' });
		} catch (err) {
			toasts.push(`Could not clear chaos: ${errorMessage(err)}`, { tone: 'err' });
		}
	}

	async resetSeed(): Promise<void> {
		try {
			const result = await api.resetSeed(this.projectId);
			this.dataRevision += 1;
			const summary = Object.entries(result.resources)
				.map(([resource, count]) => `${count} ${resource}`)
				.join(', ');
			toasts.push(`Sample data restored (${summary})`, { tone: 'ok' });
		} catch (err) {
			toasts.push(`Could not reset sample data: ${errorMessage(err)}`, { tone: 'err' });
		}
	}

	async rollback(toVersion: number): Promise<number | null> {
		try {
			const result = await api.rollback(this.projectId, toVersion);
			await this.refreshProject();
			await this.refreshVersions();
			this.dataRevision += 1;
			toasts.push(`Rolled back to v${toVersion} as v${result.version}`, { tone: 'ok' });
			return result.version;
		} catch (err) {
			toasts.push(`Could not roll back: ${errorMessage(err)}`, { tone: 'err' });
			return null;
		}
	}

	async rename(name: string): Promise<void> {
		const trimmed = name.trim();
		if (!trimmed || trimmed === this.project?.name) return;
		try {
			const result = await api.renameProject(this.projectId, trimmed);
			if (this.project) this.project = { ...this.project, name: result.project.name };
		} catch (err) {
			toasts.push(`Could not rename the project: ${errorMessage(err)}`, { tone: 'err' });
		}
	}

	async revise(prompt: string): Promise<RevisionOutcome> {
		const outcome = await api.revise(this.projectId, prompt);
		await this.refreshProject();
		await this.refreshVersions();
		const previous = outcome.version - 1;
		toasts.push(`v${outcome.version} created`, {
			tone: 'ok',
			actionLabel: `Undo (rollback to v${previous})`,
			onAction: () => {
				void this.rollback(previous);
			}
		});
		return outcome;
	}
}
