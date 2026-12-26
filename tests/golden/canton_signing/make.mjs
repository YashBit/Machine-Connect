// Makes vectors.json with Digital Asset's own packages, so our decoder and hashes are
// checked against theirs, not against ourselves. Run it in an empty folder:
//
//   npm install --ignore-scripts @canton-network/core-tx-hashing@2.2.0 \
//     @canton-network/core-ledger-proto@1.21.0
//   node make.mjs > vectors.json        (this file, copied there)
//
// Everything is fixed (key, ids, times), so the output never changes.

import { createHash, createPrivateKey, createPublicKey } from 'node:crypto'
import { computePreparedTransactionHash, computeTopologyMultiHash } from '@canton-network/core-tx-hashing'
import { PreparedTransaction, UntypedVersionedMessage, v30_topology } from '@canton-network/core-ledger-proto'

const hex = (bytes) => Buffer.from(bytes).toString('hex')
const b64 = (bytes) => Buffer.from(bytes).toString('base64')

// The organisation's key: Ed25519, seed 03 repeated (lg-testkit's TestOrgKey::new(3)).
const seed = '03'.repeat(32)
const privateKey = createPrivateKey({
    key: Buffer.from(`302e020100300506032b657004220420${seed}`, 'hex'), format: 'der', type: 'pkcs8',
})
const spki = createPublicKey(privateKey).export({ format: 'der', type: 'spki' })
const raw = spki.subarray(-32)
const fingerprint = '1220' + createHash('sha256').update(Buffer.from([0, 0, 0, 12])).update(raw).digest('hex')
const party = `lg-research::${fingerprint}`
const provider = `c8-validator::1220${'c8'.repeat(32)}`
const dso = `DSO::1220${'d5'.repeat(32)}`
const synchronizer = `global-domain::1220${'d5'.repeat(32)}`
const agentKey = '3056301006072a8648ce3d020106052b8104000a034200' + '04' + 'a7'.repeat(64)

// Values
const v = (kind, value) => ({ sum: { oneofKind: kind, [kind]: value } })
const id = (packageId, moduleName, entityName) => ({ packageId, moduleName, entityName })
const record = (recordId, fields) =>
    v('record', { recordId, fields: Object.entries(fields).map(([label, value]) => ({ label, value })) })

const DELEGATION = id('d3b947540d39a7bbf75fbd0879ab860464b34434c5092e59405b9a7277a617fc', 'Cantor8.SignedBatch', 'SignedTransferDelegation')
const PROPOSAL = id('5a'.repeat(32), 'Splice.Wallet.TransferPreapproval', 'TransferPreapprovalProposal')
const delegation = (contractId, nonce = '0') => ({
    lfVersion: '2.1', contractId, packageName: 'transfer-with-fee-v119', templateId: DELEGATION,
    argument: record(DELEGATION, {
        user: v('party', party), provider: v('party', provider), publicKey: v('text', agentKey),
        registrationId: v('text', 'reg-0190b1a27c3d7e4f8a5b6c7d8e9f0a1b'), nonce: v('int64', nonce),
    }),
    signatories: [party], stakeholders: [provider, party],
})

// Transactions
const node = (nodeId, kind, body) => ({
    nodeId, versionedNode: { oneofKind: 'v1', v1: { nodeType: { oneofKind: kind, [kind]: body } } },
})
const seedOf = (n) => new Uint8Array(32).fill(0x70 + n)
const prepared = (nodes, roots, { inputContracts = [], actAs = [party], seeds, times = {} } = {}) => ({
    transaction: {
        version: '2.1', roots, nodes,
        nodeSeeds: (seeds ?? nodes.map((n) => n.nodeId)).map((n) => ({ nodeId: Number(n), seed: seedOf(Number(n)) })),
    },
    metadata: {
        submitterInfo: { actAs, commandId: '0190b1a2-0000-7000-8000-0000000000e1' },
        synchronizerId: synchronizer, mediatorGroup: 0, transactionUuid: '0190b1a2-0000-4000-8000-0000000000f1',
        preparationTime: 1798286400000000n, inputContracts, globalKeyMapping: [], ...times,
    },
})
const input = (create) => ({
    contract: { oneofKind: 'v1', v1: create }, createdAt: 1798286000000000n, eventBlob: Uint8Array.of(1, 2, 3),
})
const created = '00' + 'ab'.repeat(32) + 'ca11'

const revoke = {
    lfVersion: '2.1', contractId: created, packageName: 'transfer-with-fee-v119', templateId: DELEGATION,
    signatories: [party], stakeholders: [provider, party], actingParties: [party],
    choiceId: 'SignedTransferDelegation_Revoke', chosenValue: record(undefined, {}), consuming: true, children: [],
    exerciseResult: v('unit', {}), choiceObservers: [], byKey: false, externalCallResults: [],
}

// Every kind of value and node, so the whole encoding is compared.
const OTHER = id('0f'.repeat(32), 'A.B', 'C.D')
const everything = record(OTHER, {
    unit: v('unit', {}), yes: v('bool', true), no: v('bool', false), int: v('int64', '-9223372036854775808'),
    numeric: v('numeric', '-1.0000000001'), at: v('timestamp', '1798286400000001'), before: v('timestamp', '-1'),
    date: v('date', 20813), old: v('date', -1), party: v('party', party), text: v('text', 'naïve ✓'),
    contract: v('contractId', created), none: v('optional', {}), some: v('optional', { value: v('int64', '7') }),
    list: v('list', { elements: [v('text', 'a'), v('text', '')] }), empty: v('list', { elements: [] }),
    textMap: v('textMap', { entries: [{ key: 'k', value: v('bool', true) }] }),
    genMap: v('genMap', { entries: [{ key: v('int64', '1'), value: v('text', 'one') }] }),
    variant: v('variant', { variantId: OTHER, constructor: 'Left', value: v('unit', {}) }),
    enum: v('enum', { enumId: undefined, constructor: 'Red' }),
})
const everyNode = prepared(
    [
        node('0', 'exercise', {
            ...revoke, templateId: OTHER, packageName: 'other', interfaceId: id('1f'.repeat(32), 'I', 'J'),
            chosenValue: everything, children: ['1', '3'], consuming: false, exerciseResult: undefined,
            choiceObservers: [provider],
        }),
        node('1', 'rollback', { children: ['2'] }),
        node('2', 'fetch', {
            lfVersion: '2.1', contractId: created, packageName: 'other', templateId: OTHER, signatories: [party],
            stakeholders: [party, provider], actingParties: [provider], interfaceId: undefined, byKey: false,
        }),
        node('3', 'create', { ...delegation('00' + 'cd'.repeat(32)), argument: everything }),
        node('4', 'create', delegation('00' + 'ef'.repeat(32), '41')),
    ],
    ['0', '4'],
    {
        seeds: ['0', '3', '4'], actAs: [party, provider], inputContracts: [input(delegation(created, '3'))],
        times: { minLedgerEffectiveTime: 1798286400000000n, maxLedgerEffectiveTime: 1798290000000000n },
    }
)

// Topology
const key = { format: 4, publicKey: spki, scheme: 0, usage: [1, 4, 5], keySpec: 1 }
const keys = { keys: [key], threshold: 1 }
const topology = (kind, body, { operation = 1, serial = 1 } = {}) => {
    const T = v30_topology.TopologyTransaction
    const data = T.toBinary({ operation, serial, mapping: { mapping: { oneofKind: kind, [kind]: body } } })
    return UntypedVersionedMessage.toBinary({ wrapper: { oneofKind: 'data', data }, version: 30 })
}
const participant = `participant::1220${'aa'.repeat(32)}`
const hosted = (permission, partySigningKeys) =>
    topology('partyToParticipant', {
        party, threshold: 1, participants: [{ participantUid: participant, permission }], partySigningKeys,
    })
const inOne = [hosted(2, keys)]
const inThree = [
    topology('namespaceDelegation', {
        namespace: fingerprint, targetKey: key, isRootDelegation: true, restriction: { oneofKind: undefined },
    }),
    topology('partyToKeyMapping', { party, threshold: 1, signingKeys: [key] }),
    hosted(2, undefined),
]

// Signing requests, as the API gives them
const request = (purpose, rest) => ({
    signing_request_id: '0190b1a2-0000-7000-8000-0000000000d1', purpose, status: 'awaiting_signature',
    rail_account_id: '0190b1a2-0000-7000-8000-0000000000a1', party_id: party, summary: 'As the ledger says.',
    algorithm: 'ed25519', ...rest, expires_at: '2026-12-26T12:30:00Z',
})
const signed = async (purpose, transaction) => {
    const bytes = PreparedTransaction.toBinary(transaction)
    const hash = await computePreparedTransactionHash(bytes, 'HASHING_SCHEME_VERSION_V2')
    return request(purpose, {
        hash_hex: hex(hash), prepared_transaction_b64: b64(bytes), hashing_scheme_version: 'HASHING_SCHEME_VERSION_V2',
    })
}
const opened = async (transactions) =>
    request('open_account', {
        hash_hex: hex(Buffer.from(await computeTopologyMultiHash(transactions), 'base64')),
        topology_transactions_b64: transactions.map(b64),
    })
const proposal = {
    lfVersion: '2.1', contractId: '00' + 'be'.repeat(32), packageName: 'splice-wallet', templateId: PROPOSAL,
    argument: record(PROPOSAL, {
        receiver: v('party', party), provider: v('party', provider),
        expectedDso: v('optional', { value: v('party', dso) }),
    }),
    signatories: [party], stakeholders: [provider, party],
}
const one = (kind, body, options) => prepared([node('0', kind, body)], ['0'], options)

console.log(JSON.stringify({
    organisation_seed_hex: seed, party_id: party, provider, agent_public_key_der_hex: agentKey,
    requests: {
        open_account_in_one: await opened(inOne),
        open_account_in_three: await opened(inThree),
        accept_deposits: await signed('accept_deposits', one('create', proposal)),
        register_agent: await signed('register_agent', one('create', delegation('00' + 'fe'.repeat(32)))),
        revoke_agent: await signed('revoke_agent', one('exercise', revoke, { inputContracts: [input(delegation(created, '3'))] })),
    },
    // What a compromised Liquid Gate might ask for, each with its true hash.
    refused: {
        every_kind_of_node: await signed('register_agent', everyNode),
        another_party_acts_too: await signed('register_agent', one('create', delegation('00' + 'fe'.repeat(32)), { actAs: [party, provider] })),
        a_used_nonce: await signed('register_agent', one('create', delegation('00' + 'fe'.repeat(32), '1'))),
        another_package: await signed('register_agent', one('create', {
            ...delegation('00' + 'fe'.repeat(32)), templateId: { ...DELEGATION, packageId: '66'.repeat(32) },
        })),
        a_second_thing: await signed('register_agent', prepared(
            [node('0', 'create', delegation('00' + 'fe'.repeat(32))), node('1', 'create', delegation('00' + 'fd'.repeat(32)))],
            ['0', '1'],
        )),
        a_participant_that_can_act_alone: await opened([hosted(1, keys)]),
        another_key_too: await opened([hosted(2, {
            keys: [key, { ...key, publicKey: Buffer.concat([spki.subarray(0, 12), Buffer.alloc(32, 9)]) }], threshold: 1,
        })]),
        no_key: await opened([hosted(2, undefined)]),
        a_removal: await opened([...inOne, topology('partyToKeyMapping', { party, threshold: 1, signingKeys: [key] }, { operation: 2 })]),
    },
}, null, 1))
