/** `https://github.com/<owner>/<repo>/pull/<n>` -> `<owner>/<repo>#<n>`; anything else is returned as is. */
export function shortPr(url: string): string {
  const m = /^https:\/\/github\.com\/([^/]+)\/([^/]+)\/pull\/(\d+)$/.exec(url);
  return m ? `${m[1]}/${m[2]}#${m[3]}` : url;
}
