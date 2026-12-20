// Typed HTTP client. Every request goes through here so problem+json errors parse consistently.

import type {
	AuditReport,
	ChaosConfig,
	CreatedProject,
	DriftReport,
	EndpointChaos,
	ListMeta,
	ListResponse,
	PresetSummary,
	Problem,
	Project,
	ProjectBlueprint,
	ProjectView,
	RequestLog,
	RequestLogSummary,
	RevisionOutcome,
	VersionSummary,
} from './types';

export class ApiError extends Error {
	status: number;
	code: string;
	detail: string;
	errors: { field: string; code: string; message: string }[];
	hint?: string;

	constructor(status: number, problem: Problem) {
		super(problem.detail || problem.title || 'Request failed');
		this.name = 'ApiError';
		this.status = status;
		this.code = problem.code || 'unknown';
		this.detail = problem.detail || problem.title || 'Request failed';
		this.errors = problem.errors ?? [];
		this.hint = problem.hint;
	}
}

function isProblem(value: unknown): value is Problem {
	return (
		typeof value === 'object' &&
		value !== null &&
		typeof (value as Problem).detail === 'string' &&
		typeof (value as Problem).code === 'string'
	);
}

interface RequestOptions {
	body?: unknown;
	formData?: FormData;
	signal?: AbortSignal;
}

async function request<T>(method: string, path: string, options: RequestOptions = {}): Promise<T> {
	const headers: Record<string, string> = {};
	let body: BodyInit | undefined;
	if (options.formData) {
		body = options.formData;
	} else if (options.body !== undefined) {
		headers['content-type'] = 'application/json';
		body = JSON.stringify(options.body);
	}
	let response: Response;
	try {
		response = await fetch(path, {
			method,
			headers,
			body,
			credentials: 'same-origin',
			signal: options.signal
		});
	} catch (error) {
		if (error instanceof DOMException && error.name === 'AbortError') throw error;
		throw new ApiError(0, {
			type: 'about:blank',
			title: 'Network error',
			status: 0,
			code: 'network_error',
			detail: 'Could not reach the Mocksmith server. Check that it is running and try again.'
		});
	}
	const text = await response.text();
	let parsed: unknown = null;
	if (text) {
		try {
			parsed = JSON.parse(text);
		} catch {
			parsed = text;
		}
	}
	if (!response.ok) {
		const problem: Problem = isProblem(parsed)
			? parsed
			: {
					type: 'about:blank',
					title: response.statusText || 'Request failed',
					status: response.status,
					code: 'http_error',
					detail:
						typeof parsed === 'string' && parsed.trim()
							? parsed.slice(0, 200)
							: `The server returned status ${response.status}.`
				};
		throw new ApiError(response.status, problem);
	}
	return parsed as T;
}

export const api = {
	getPresets: () => request<{ presets: PresetSummary[] }>('GET', '/api/presets'),

	createFromPreset: (slug: string) =>
		request<CreatedProject>('POST', `/api/projects/preset/${encodeURIComponent(slug)}`),

	createFromSource: (source: Record<string, unknown>) =>
		request<CreatedProject>('POST', '/api/projects', { body: { source } }),

	createFromImage: (file: File) => {
		const form = new FormData();
		form.append('kind', 'image');
		form.append('file', file);
		return request<CreatedProject>('POST', '/api/projects', { formData: form });
	},

	getProject: (id: string) => request<ProjectView>('GET', `/api/projects/${id}`),

	renameProject: (id: string, name: string) =>
		request<{ project: Project }>('PATCH', `/api/projects/${id}`, { body: { name } }),

	listVersions: (id: string) =>
		request<{ versions: VersionSummary[] }>('GET', `/api/projects/${id}/versions`),

	getVersion: (id: string, version: number) =>
		request<{ version: number; blueprint: ProjectBlueprint }>(
			'GET',
			`/api/projects/${id}/versions/${version}`
		),

	rollback: (id: string, toVersion: number) =>
		request<{ version: number }>('POST', `/api/projects/${id}/rollback`, {
			body: { to_version: toVersion }
		}),

	setChaos: (id: string, endpointId: string, chaos: EndpointChaos) =>
		request<{ endpoint_id: string; chaos: EndpointChaos | null }>(
			'PUT',
			`/api/projects/${id}/chaos/${encodeURIComponent(endpointId)}`,
			{ body: chaos }
		),

	clearChaos: (id: string) => request<void>('DELETE', `/api/projects/${id}/chaos`),

	resetSeed: (id: string) =>
		request<{ resources: Record<string, number> }>('POST', `/api/projects/${id}/reset-seed`),

	listData: (id: string, resource: string, params: Record<string, string | number | undefined>) => {
		const query = new URLSearchParams();
		for (const [key, value] of Object.entries(params)) {
			if (value !== undefined && value !== '') query.set(key, String(value));
		}
		const suffix = query.toString() ? `?${query.toString()}` : '';
		return request<ListResponse<Record<string, unknown>> & { meta: ListMeta }>(
			'GET',
			`/api/projects/${id}/data/${encodeURIComponent(resource)}${suffix}`
		);
	},

	createData: (id: string, resource: string, data: Record<string, unknown>) =>
		request<Record<string, unknown>>(
			'POST',
			`/api/projects/${id}/data/${encodeURIComponent(resource)}`,
			{ body: data }
		),

	updateData: (
		id: string,
		resource: string,
		key: string | number,
		data: Record<string, unknown>
	) =>
		request<Record<string, unknown>>(
			'PATCH',
			`/api/projects/${id}/data/${encodeURIComponent(resource)}/${encodeURIComponent(String(key))}`,
			{ body: data }
		),

	deleteData: (id: string, resource: string, key: string | number) =>
		request<void>(
			'DELETE',
			`/api/projects/${id}/data/${encodeURIComponent(resource)}/${encodeURIComponent(String(key))}`
		),

	listLogs: (id: string, params: { limit?: number; before_id?: number } = {}) => {
		const query = new URLSearchParams();
		if (params.limit) query.set('limit', String(params.limit));
		if (params.before_id) query.set('before_id', String(params.before_id));
		const suffix = query.toString() ? `?${query.toString()}` : '';
		return request<{ logs: RequestLogSummary[] }>('GET', `/api/projects/${id}/logs${suffix}`);
	},

	getLog: (id: string, logId: number) =>
		request<RequestLog>('GET', `/api/projects/${id}/logs/${logId}`),

	testToken: (id: string) =>
		request<{ token: string; expires_at: string; user: Record<string, unknown> }>(
			'POST',
			`/api/projects/${id}/test-token`
		),

	registerDemoUser: (projectId: string, email = 'demo@example.com', password = 'demo-password') =>
		request<{ user: Record<string, unknown>; token: string }>(
			'POST',
			`/api/m/${projectId}/auth/register`,
			{ body: { email, password, name: 'Demo User' } }
		),

	revise: (id: string, prompt: string) =>
		request<RevisionOutcome>('POST', `/api/projects/${id}/revise`, { body: { prompt } }),

	verifyBackend: (
		id: string,
		body: { target_base_url: string; include_writes: boolean; auth_header?: string | null },
		signal?: AbortSignal
	) => request<DriftReport>('POST', `/api/projects/${id}/verify-backend`, { body, signal }),

	agentReadiness: (id: string) =>
		request<AuditReport>('GET', `/api/projects/${id}/agent-readiness`),

	exportUrl: (id: string, format: string) => `/api/projects/${id}/export/${format}`
};

export type { ChaosConfig };
