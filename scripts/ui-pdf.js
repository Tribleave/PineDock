// SPDX-License-Identifier: MIT
// Exercise the shipped PDF.js renderer and worker with a synthetic PDF.
// All offsets are bytes because the constructed document contains only ASCII.
function testPDF() {
  const page = (label, color) => {
    const stream = [
      color + ' rg 0 0 400 480 re f',
      '1 1 1 rg BT /F1 17 Tf 24 340 Td (' + label + ') Tj ET',
    ].join('\n');
    return '<< /Length ' + stream.length + ' >>\nstream\n' + stream + '\nendstream';
  };
  const sheet = (id) =>
    '<< /Type /Page /Parent 2 0 R /MediaBox [0 0 400 480] ' +
    '/Resources << /Font << /F1 5 0 R >> >> /Contents ' +
    id +
    ' 0 R >>';
  const objects = [
    '<< /Type /Catalog /Pages 2 0 R >>',
    '<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] >>',
    sheet(6),
    sheet(7),
    '<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>',
    page('Mountain', '0 0.7 0.4'),
    page('Summit', '0.8 0 0.3'),
  ];
  let pdf = '%PDF-1.4\n';
  const offsets = [];
  objects.forEach((obj, i) => {
    offsets.push(pdf.length);
    pdf += i + 1 + ' 0 obj\n' + obj + '\nendobj\n';
  });
  // Force a range request for the trailer.
  pdf += ('%' + 'x'.repeat(99) + '\n').repeat(6100);
  const offset = pdf.length;
  return (
    pdf +
    'xref\n0 8\n0000000000 65535 f \n' +
    offsets.map((o) => String(o).padStart(10, '0') + ' 00000 n \n').join('') +
    'trailer\n<< /Size 8 /Root 1 0 R >>\nstartxref\n' +
    offset +
    '\n%%EOF\n'
  );
}
const pdfFile = testPDF();
const chunkSize = 256 * 1024;
let reads = 0,
  closes = 0;
const original = window.__TAURI_INTERNALS__.invoke;
chosen = { readOnly: true };
const row = {
  name: 'Notes.PDF',
  path: '/Notes.PDF',
  rev: '1',
  dir: false,
  size: pdfFile.length,
  mtime: 1780000000,
};
window.__TAURI_INTERNALS__.invoke = async (cmd, req) => {
  const { action, kw } = req;
  if (action === 'list') return { entries: [row] };
  if (action === 'preview')
    return {
      kind: 'pdf',
      document: '42',
      data: btoa(pdfFile.slice(0, chunkSize)),
      length: pdfFile.length,
      chunk: chunkSize,
    };
  if (action === 'pdf_read') {
    expect(
      kw.document === '42' &&
        kw.start >= 0 &&
        kw.end > kw.start &&
        kw.end <= pdfFile.length &&
        kw.end - kw.start <= chunkSize,
      'range',
    );
    reads++;
    return btoa(pdfFile.slice(kw.start, kw.end));
  }
  if (action === 'pdf_close') {
    expect(kw.document === '42', 'close wrong PDF');
    closes++;
    return {};
  }
  return original(cmd, req);
};
async function readerWait(condition, label) {
  for (let i = 0; i < 220; i++) {
    if (condition()) return;
    const error = $('.pdf-feedback span');
    if (error) throw Error(label + ' ' + error.textContent);
    await frame();
  }
  throw Error('timeout ' + label);
}
async function testReader() {
  await readerWait(() => $('.entry .filename'), 'library');
  $('.entry .filename').click();
  const drawn = (word) => !$('.pdf-feedback') && $('.pdf-text')?.textContent.includes(word);
  await readerWait(() => drawn('Mountain'), 'first page');
  expect(reads > 0, 'trailer not read');
  const pixel = () => $('.paper canvas').getContext('2d').getImageData(12, 12, 1, 1).data;
  expect(pixel()[1] > pixel()[0], 'first color');
  $('.next-page').click();
  await readerWait(() => drawn('Summit'), 'next page');
  expect(pixel()[0] > pixel()[1], 'next color');
  const width = $('.paper canvas').width;
  $('.zoom-in').click();
  await readerWait(() => drawn('Summit') && $('.paper canvas').width > width, 'zoom');
  $('.pdf-find').click();
  await frame();
  const search = $('.pdf-search input');
  search.value = 'mountain';
  search.dispatchEvent(new Event('input'));
  await frame();
  $('.pdf-search').requestSubmit();
  await readerWait(() => drawn('Mountain') && $('.pdf-text .match'), 'search');
  $('.dialog .close').click();
  await readerWait(() => !$('.reader') && closes === 1, 'release descriptor');
  document.title = 'OK PDF range reads, page colors, text, zoom, search and close';
}
testReader().catch((e) => (document.title = 'ERROR ' + String(e)));
