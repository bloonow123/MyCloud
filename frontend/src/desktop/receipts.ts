// One small, local acknowledgement per writer scope. Losing this hint can
// only retain a receipt; it must never keep an otherwise valid write pending.
export function previousReceipt(library:string,scope:string) {
  try {
    const release=localStorage.getItem('mycloud:receipt:'+library+':'+scope)
    if (release) return {release}
  } catch { /* No verified acknowledgement available. */ }
  return {}
}

// Only after checking the receipt and durably clearing its pending request.
export function acknowledge(library:string,scope:string,requestId:string) {
  try {
    localStorage.setItem('mycloud:receipt:'+library+':'+scope,requestId)
  } catch { /* Keep the backend receipt if local storage is unavailable. */ }
}
