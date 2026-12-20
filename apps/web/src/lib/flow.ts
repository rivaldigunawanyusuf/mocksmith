// Flow Map node data contracts shared by the graph builder and custom nodes.

import type { Node } from '@xyflow/svelte';

export type ScreenNodeData = {
	kind: 'screen';
	screenId: string;
	name: string;
	endpointIds: string[];
	provenance: string;
	dimmed: boolean;
	highlighted: boolean;
};

export type EndpointNodeData = {
	kind: 'endpoint';
	endpointId: string;
	method: string;
	path: string;
	summary: string;
	provenance: string;
	authRequired: boolean;
	chaosActive: boolean;
	live?: { status: number; durationMs: number; simulatedMs: number; coalesced: number };
	pulseTone?: 'ok' | 'warn' | 'err';
	dimmed: boolean;
	highlighted: boolean;
};

export type TableNodeData = {
	kind: 'table';
	resourceName: string;
	label: string;
	rowCount: number;
	provenance: string;
	dimmed: boolean;
	highlighted: boolean;
};

export type ScreenFlowNode = Node<ScreenNodeData, 'screen'>;
export type EndpointFlowNode = Node<EndpointNodeData, 'endpoint'>;
export type TableFlowNode = Node<TableNodeData, 'table'>;
export type FlowNode = ScreenFlowNode | EndpointFlowNode | TableFlowNode;
