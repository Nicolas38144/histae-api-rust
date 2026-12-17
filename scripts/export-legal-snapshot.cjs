// Feed this file to Node on stdin inside the OLD api container. Only the
// effective legal metadata is exported, never the container environment.
'use strict';
const kinds = [
  'terms_of_service_acceptance', 'privacy_notice_acknowledgement',
  'sensitive_data_consent', 'location_consent',
];

async function snapshot() {
  const response = await fetch('http://127.0.0.1:8080/api/legal/documents', {
    redirect: 'error', signal: AbortSignal.timeout(10000),
  });
  if (!response.ok) throw new Error('Catalogue unavailable');
  const { documents } = await response.json();
  if (!Array.isArray(documents) || documents.length !== kinds.length) throw new Error('Incomplete catalogue');
  const editions = kinds.map(consent_type => {
    const { required_document_version, document_date } =
      documents.find(d => d.consent_type === consent_type) ?? {};
    if (typeof required_document_version !== 'string'
      || !/^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$/.test(required_document_version)
      || (document_date !== null && (typeof document_date !== 'string'
        || !/^\d{4}-\d{2}-\d{2}$/.test(document_date)
        || new Date(document_date).toISOString().slice(0, 10) !== document_date))) {
      throw new Error('Invalid legal metadata');
    }
    return { consent_type, required_document_version, document_date };
  });
  const result = JSON.stringify({
    documents: editions,
    review_reference: process.env.LEGAL_REVIEW_REFERENCE || null,
  });
  if (Buffer.byteLength(result) >= 16384) throw new Error('Snapshot too large');
  console.log(result);
}

snapshot().catch(() => {
  console.error('Legal snapshot failed. Keep the existing API and its configuration.');
  process.exitCode = 1;
});
