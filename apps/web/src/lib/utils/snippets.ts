// Copyable request snippets built from an endpoint and the current blueprint.

import type { Endpoint } from '../api/types';

export type SnippetKind = 'fetch' | 'axios' | 'curl';

export interface SnippetInput {
	endpoint: Endpoint;
	url: string;
	body?: Record<string, unknown>;
	token?: string | null;
}

function headerLines(input: SnippetInput): [string, string][] {
	const headers: [string, string][] = [];
	if (input.body !== undefined) headers.push(['Content-Type', 'application/json']);
	if (input.token) headers.push(['Authorization', `Bearer ${input.token}`]);
	else if (input.endpoint.auth_required) headers.push(['Authorization', 'Bearer $TOKEN']);
	return headers;
}

export function buildSnippet(kind: SnippetKind, input: SnippetInput): string {
	const method = input.endpoint.method;
	const headers = headerLines(input);
	const bodyText = input.body !== undefined ? JSON.stringify(input.body) : undefined;

	if (kind === 'curl') {
		const lines = [`curl -X ${method} '${input.url}'`];
		for (const [name, value] of headers) lines.push(`  -H '${name}: ${value}'`);
		if (bodyText !== undefined) lines.push(`  -d '${bodyText}'`);
		return lines.join(' \\\n');
	}

	if (kind === 'axios') {
		const options: string[] = [];
		if (headers.length > 0) {
			const headerObject = headers
				.map(([name, value]) => `    '${name}': '${value}'`)
				.join(',\n');
			options.push(`  headers: {\n${headerObject}\n  }`);
		}
		const args = [`'${input.url}'`];
		if (bodyText !== undefined) args.push(bodyText);
		if (options.length > 0) args.push(`{\n${options.join(',\n')}\n}`);
		return `import axios from 'axios';\n\nconst { data } = await axios.${method.toLowerCase()}(${args.join(', ')});\nconsole.log(data);`;
	}

	const headerObject =
		headers.length > 0
			? `{\n${headers.map(([name, value]) => `    '${name}': '${value}'`).join(',\n')}\n  }`
			: '{}';
	const initParts = [`method: '${method}'`, `headers: ${headerObject}`];
	if (bodyText !== undefined) initParts.push(`body: JSON.stringify(${bodyText})`);
	return `const response = await fetch('${input.url}', {\n  ${initParts.join(',\n  ')}\n});\nconst data = response.status === 204 ? null : await response.json();\nconsole.log(response.status, data);`;
}
