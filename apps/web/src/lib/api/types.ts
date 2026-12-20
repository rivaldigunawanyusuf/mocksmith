// Contract types mirrored from crates/core-types and the api-server problem format.

export type FieldType =
	| 'string'
	| 'text'
	| 'integer'
	| 'number'
	| 'boolean'
	| 'datetime'
	| 'date'
	| 'uuid'
	| 'email'
	| 'url'
	| 'enum'
	| 'json';

export type Provenance = 'schema_verified' | 'ai_inferred' | 'user_edited';

export interface FieldRef {
	resource: string;
	field: string;
}

export interface SourceRef {
	file?: string | null;
	line?: number | null;
	note?: string | null;
}

export interface Field {
	name: string;
	type: FieldType;
	required: boolean;
	nullable: boolean;
	read_only: boolean;
	unique: boolean;
	enum_values?: string[];
	min?: number | null;
	max?: number | null;
	max_length?: number | null;
	default?: unknown;
	references?: FieldRef | null;
	description?: string | null;
	provenance: Provenance;
	source_ref?: SourceRef | null;
}

export interface Resource {
	name: string;
	label: string;
	description?: string | null;
	primary_key: string;
	id_strategy: 'increment' | 'increment' | 'uuid';
	fields: Field[];
	seed: Record<string, unknown>[];
	seed_source: string;
	provenance: Provenance;
}

export type HttpMethod = 'GET' | 'POST' | 'PUT' | 'PATCH' | 'DELETE';
export type Action = 'list' | 'get' | 'create' | 'replace' | 'update' | 'delete' | 'custom';

export interface Endpoint {
	id: string;
	method: HttpMethod;
	path: string;
	resource?: string | null;
	action: Action;
	auth_required: boolean;
	summary: string;
	response_shape: 'envelope' | 'bare_array' | 'object';
	custom_response?: unknown;
	provenance: Provenance;
}

export interface Screen {
	id: string;
	name: string;
	description?: string | null;
	endpoint_ids: string[];
	provenance: Provenance;
}

export interface AuthConfig {
	enabled: boolean;
	token_ttl_secs: number;
}

export interface ProjectBlueprint {
	schema_version: number;
	name: string;
	description?: string | null;
	source: { kind: string; label: string; ai_model?: string | null };
	auth: AuthConfig;
	resources: Resource[];
	endpoints: Endpoint[];
	screens: Screen[];
}

export interface Project {
	id: string;
	name: string;
	current_version: number;
	created_at: string;
	expires_at: string;
}

export interface EndpointChaos {
	require_auth: boolean;
	delay_ms: number;
	force_status: number | null;
}

export type ChaosConfig = Record<string, EndpointChaos>;

export interface VersionSummary {
	version: number;
	parent_version: number | null;
	created_by: string;
	change_summary: string;
	created_at: string;
}

export interface RequestLogSummary {
	id: number;
	received_at: string;
	method: string;
	path: string;
	endpoint_id: string | null;
	status: number;
	duration_ms: number;
	simulated_delay_ms: number;
	chaos: string[];
	origin: string;
}

export interface RequestLog extends RequestLogSummary {
	query: string | null;
	client_ip_hash: string | null;
	request_headers: Record<string, unknown>;
	request_body: string | null;
	response_body: string | null;
	response_size_bytes: number;
}

export interface ProjectView {
	project: Project;
	urls: { base_url: string; mcp_url: string };
	blueprint: ProjectBlueprint;
	chaos: ChaosConfig;
}

export interface ImportReport {
	kind: string;
	verified_items: number;
	inferred_items: number;
	unresolved: { file?: string | null; line?: number | null; reason: string }[];
	warnings: string[];
	ai_model?: string | null;
	ai_latency_ms?: number | null;
}

export interface CreatedProject {
	project: Project;
	urls: { base_url: string; mcp_url: string };
	import_report: ImportReport;
}

export interface PresetSummary {
	slug: string;
	name: string;
	description: string;
	resources: number;
	endpoints: number;
}

export interface ListMeta {
	page: number;
	limit: number;
	total: number;
	total_pages: number;
}

export interface ListResponse<T> {
	data: T[];
	meta: ListMeta;
}

export interface FieldError {
	field: string;
	code: string;
	message: string;
}

export interface Problem {
	type: string;
	title: string;
	status: number;
	code: string;
	detail: string;
	errors?: FieldError[];
	hint?: string;
	chaos?: boolean;
}

export interface TrafficEvent {
	log_id: number;
	received_at: string;
	method: string;
	path: string;
	endpoint_id: string;
	status: number;
	duration_ms: number;
	simulated_delay_ms: number;
	chaos: string[];
	origin: 'external' | 'workspace' | 'mcp';
	resource?: string;
	screen_ids?: string[];
	request_headers?: Record<string, unknown>;
	request_body_preview?: string;
	response_body_preview?: string;
	response_size_bytes?: number;
}

export interface BlueprintVersionEvent {
	version: number;
	created_by: string;
	change_summary: string;
}

export interface ChaosChangedEvent {
	endpoint_id: string;
	chaos: EndpointChaos | null;
}

export interface RecordsChangedEvent {
	resource: string;
	op: 'create' | 'update' | 'delete';
	key: unknown;
	origin: string;
}

export interface VerifyProgressEvent {
	done: number;
	total: number;
	current_endpoint_id: string;
}

export interface RevisionOutcome {
	version: number;
	summary: string;
	diff: { summary: string; added: string[]; removed: string[]; changed: string[] };
	ai_model: string;
	ai_latency_ms: number;
}

export interface VerifyCheck {
	check: string;
	field?: string;
	expected?: string;
	actual?: string;
	result: 'pass' | 'drift' | 'skip' | 'info' | 'error';
	note?: string;
}

export interface VerifyEndpointReport {
	endpoint_id: string;
	method: string;
	path: string;
	result: 'pass' | 'drift' | 'skip' | 'error';
	checks: VerifyCheck[];
}

export interface DriftReport {
	target_base_url: string;
	blueprint_version: number;
	started_at: string;
	duration_ms: number;
	summary: { pass: number; drift: number; skip: number; error: number };
	endpoints: VerifyEndpointReport[];
}

export interface AuditFinding {
	target: string;
	message: string;
	fix: string;
}

export interface AuditCheck {
	id: string;
	weight: number;
	points: number;
	passed: number;
	total: number;
	findings: AuditFinding[];
}

export interface AuditReport {
	score: number;
	checks: AuditCheck[];
}
