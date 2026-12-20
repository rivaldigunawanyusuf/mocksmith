// Display helpers: tones, labels, latency, and typed form parsing.

import type { Endpoint, Field, HttpMethod, ProjectBlueprint, Provenance, Resource } from '../api/types';

export type Tone = 'ok' | 'info' | 'warn' | 'err' | 'patch' | 'verified' | 'inferred' | 'neutral';

export function statusTone(status: number): Tone {
	if (status >= 500) return 'err';
	if (status >= 400) return 'warn';
	if (status >= 300) return 'info';
	if (status >= 200) return 'ok';
	return 'neutral';
}

export function methodTone(method: string): Tone {
	switch (method.toUpperCase()) {
		case 'GET':
			return 'info';
		case 'POST':
			return 'ok';
		case 'PUT':
			return 'warn';
		case 'PATCH':
			return 'patch';
		case 'DELETE':
			return 'err';
		default:
			return 'neutral';
	}
}

export const toneBadgeClass: Record<Tone, string> = {
	ok: 'bg-ok-tint text-ok',
	info: 'bg-info-tint text-info',
	warn: 'bg-warn-tint text-warn',
	err: 'bg-err-tint text-err',
	patch: 'bg-patch-tint text-patch',
	verified: 'bg-verified-tint text-verified',
	inferred: 'bg-inferred-tint text-inferred',
	neutral: 'bg-elevated text-ink-2'
};

export const toneStroke: Record<'ok' | 'warn' | 'err', string> = {
	ok: 'var(--ms-pulse-ok)',
	warn: 'var(--ms-pulse-warn)',
	err: 'var(--ms-pulse-err)'
};

export function provenanceLabel(provenance: Provenance | string): string {
	switch (provenance) {
		case 'schema_verified':
			return 'SCHEMA-VERIFIED';
		case 'ai_inferred':
			return 'AI-INFERRED';
		case 'user_edited':
			return 'USER EDITED';
		default:
			return String(provenance).toUpperCase();
	}
}

export function formatMs(ms: number): string {
	if (!Number.isFinite(ms)) return '0 ms';
	if (ms < 1000) return `${ms.toFixed(2)} ms`;
	return `${(ms / 1000).toFixed(2)} s`;
}

export function timeAgo(iso: string): string {
	const then = new Date(iso).getTime();
	if (Number.isNaN(then)) return '';
	const seconds = Math.max(0, Math.round((Date.now() - then) / 1000));
	if (seconds < 10) return 'just now';
	if (seconds < 60) return `${seconds}s ago`;
	const minutes = Math.round(seconds / 60);
	if (minutes < 60) return `${minutes} min ago`;
	const hours = Math.round(minutes / 60);
	if (hours < 24) return `${hours}h ago`;
	return `${Math.round(hours / 24)}d ago`;
}

export function clockTime(iso: string): string {
	const date = new Date(iso);
	if (Number.isNaN(date.getTime())) return '';
	return date.toLocaleTimeString([], { hour12: false, hour: '2-digit', minute: '2-digit', second: '2-digit' });
}

export function prettyJson(value: unknown): string {
	if (value === null || value === undefined) return '';
	if (typeof value === 'string') {
		try {
			return JSON.stringify(JSON.parse(value), null, 2);
		} catch {
			return value;
		}
	}
	try {
		return JSON.stringify(value, null, 2);
	} catch {
		return String(value);
	}
}

export function fieldTypeLabel(field: Field): string {
	switch (field.type) {
		case 'enum':
			return field.enum_values && field.enum_values.length > 0
				? `enum(${field.enum_values.length})`
				: 'enum';
		case 'integer':
			return 'int';
		case 'boolean':
			return 'bool';
		case 'datetime':
			return 'datetime';
		default:
			return field.type;
	}
}

export function isWriteAction(action: Endpoint['action']): boolean {
	return action === 'create' || action === 'replace' || action === 'update' || action === 'delete';
}

export function exampleValueForField(field: Field, blueprint: ProjectBlueprint): unknown {
	if (field.references) {
		const target = blueprint.resources.find((resource) => resource.name === field.references?.resource);
		const seedValue = target?.seed[0]?.[field.references.field];
		if (seedValue !== undefined) return seedValue;
		return field.type === 'uuid' ? '00000000-0000-7000-8000-000000000001' : 1;
	}
	if (field.default !== undefined && field.default !== null) return field.default;
	switch (field.type) {
		case 'integer':
			return 1;
		case 'number':
			return 19.5;
		case 'boolean':
			return true;
		case 'enum':
			return field.enum_values?.[0] ?? 'value';
		case 'email':
			return 'ava.mercer@example.com';
		case 'url':
			return 'https://example.com';
		case 'uuid':
			return '00000000-0000-7000-8000-000000000001';
		case 'date':
			return '2026-10-01';
		case 'datetime':
			return '2026-10-01T10:00:00Z';
		case 'json':
			return {};
		default:
			return 'sample';
	}
}

/** Example JSON body for create or update snippets, using only writable fields. */
export function exampleBody(
	resource: Resource,
	blueprint: ProjectBlueprint,
	mode: 'create' | 'update'
): Record<string, unknown> | undefined {
	const body: Record<string, unknown> = {};
	const writable = resource.fields.filter((field) => !field.read_only);
	for (const field of writable) {
		if (mode === 'create') {
			if (field.required || field.references) body[field.name] = exampleValueForField(field, blueprint);
		} else if (field.name === 'status' || field.type === 'enum') {
			body[field.name] = exampleValueForField(field, blueprint);
		}
	}
	if (mode === 'update' && Object.keys(body).length === 0 && writable.length > 0) {
		body[writable[0].name] = exampleValueForField(writable[0], blueprint);
	}
	return Object.keys(body).length > 0 ? body : undefined;
}

export type ParsedInput = { ok: true; value: unknown } | { ok: false; message: string };

/** Converts a text input value into the typed JSON value a field expects. */
export function parseFieldInput(field: Field, raw: string): ParsedInput {
	const text = raw.trim();
	if (text === '') {
		if (field.nullable) return { ok: true, value: null };
		if (field.required) return { ok: false, message: 'is required' };
		return { ok: true, value: null };
	}
	let value: unknown;
	switch (field.type) {
		case 'integer': {
			if (!/^-?\d+$/.test(text)) return { ok: false, message: 'expected an integer' };
			value = Number.parseInt(text, 10);
			break;
		}
		case 'number': {
			const parsed = Number(text);
			if (!Number.isFinite(parsed)) return { ok: false, message: 'expected a number' };
			value = parsed;
			break;
		}
		case 'boolean': {
			if (text !== 'true' && text !== 'false')
				return { ok: false, message: 'expected true or false' };
			value = text === 'true';
			break;
		}
		case 'enum': {
			if (field.enum_values && !field.enum_values.includes(text)) {
				return { ok: false, message: `must be one of: ${field.enum_values.join(', ')}` };
			}
			value = text;
			break;
		}
		case 'json': {
			try {
				value = JSON.parse(text);
			} catch {
				return { ok: false, message: 'expected valid JSON' };
			}
			break;
		}
		default:
			value = raw;
	}
	if (typeof value === 'number') {
		if (field.min !== undefined && field.min !== null && value < field.min)
			return { ok: false, message: `must be >= ${field.min}` };
		if (field.max !== undefined && field.max !== null && value > field.max)
			return { ok: false, message: `must be <= ${field.max}` };
	}
	if (typeof value === 'string' && field.max_length && value.length > field.max_length) {
		return { ok: false, message: `must be at most ${field.max_length} characters` };
	}
	return { ok: true, value };
}

/** Renders a record value as editable text. */
export function valueToInput(value: unknown): string {
	if (value === null || value === undefined) return '';
	if (typeof value === 'object') return JSON.stringify(value);
	return String(value);
}

export function keyOf(resource: Resource, record: Record<string, unknown>): string {
	const key = record[resource.primary_key];
	return key === undefined || key === null ? '' : String(key);
}

export function resolvePath(endpoint: Endpoint, resource: Resource | undefined): string {
	if (!endpoint.path.includes('{')) return endpoint.path;
	const key = resource?.seed[0]?.[resource.primary_key];
	const fallback = resource?.id_strategy === 'uuid' ? '00000000-0000-7000-8000-000000000001' : '1';
	return endpoint.path.replace(/\{[^}]+\}/g, encodeURIComponent(String(key ?? fallback)));
}

export function shortUrl(url: string, max = 42): string {
	if (url.length <= max) return url;
	const keep = Math.floor((max - 1) / 2);
	return `${url.slice(0, keep)}…${url.slice(url.length - keep)}`;
}

export function errorMessage(error: unknown): string {
	if (error instanceof Error) return error.message;
	return String(error);
}

export function methodLabel(method: HttpMethod | string): string {
	return String(method).toUpperCase();
}
