// DOMException WebIDL legacy error code constants (static + prototype) and Symbol.toStringTag.

const d = new DOMException("not found", "NotFoundError");

const statics = [
  DOMException.INDEX_SIZE_ERR,
  DOMException.DOMSTRING_SIZE_ERR,
  DOMException.HIERARCHY_REQUEST_ERR,
  DOMException.WRONG_DOCUMENT_ERR,
  DOMException.INVALID_CHARACTER_ERR,
  DOMException.NO_DATA_ALLOWED_ERR,
  DOMException.NO_MODIFICATION_ALLOWED_ERR,
  DOMException.NOT_FOUND_ERR,
  DOMException.NOT_SUPPORTED_ERR,
  DOMException.INUSE_ATTRIBUTE_ERR,
  DOMException.INVALID_STATE_ERR,
  DOMException.SYNTAX_ERR,
  DOMException.INVALID_MODIFICATION_ERR,
  DOMException.NAMESPACE_ERR,
  DOMException.INVALID_ACCESS_ERR,
  DOMException.VALIDATION_ERR,
  DOMException.TYPE_MISMATCH_ERR,
  DOMException.SECURITY_ERR,
  DOMException.NETWORK_ERR,
  DOMException.ABORT_ERR,
  DOMException.URL_MISMATCH_ERR,
  DOMException.QUOTA_EXCEEDED_ERR,
  DOMException.TIMEOUT_ERR,
  DOMException.INVALID_NODE_TYPE_ERR,
  DOMException.DATA_CLONE_ERR,
];

const instances = [
  d.INDEX_SIZE_ERR,
  d.DOMSTRING_SIZE_ERR,
  d.HIERARCHY_REQUEST_ERR,
  d.WRONG_DOCUMENT_ERR,
  d.INVALID_CHARACTER_ERR,
  d.NO_DATA_ALLOWED_ERR,
  d.NO_MODIFICATION_ALLOWED_ERR,
  d.NOT_FOUND_ERR,
  d.NOT_SUPPORTED_ERR,
  d.INUSE_ATTRIBUTE_ERR,
  d.INVALID_STATE_ERR,
  d.SYNTAX_ERR,
  d.INVALID_MODIFICATION_ERR,
  d.NAMESPACE_ERR,
  d.INVALID_ACCESS_ERR,
  d.VALIDATION_ERR,
  d.TYPE_MISMATCH_ERR,
  d.SECURITY_ERR,
  d.NETWORK_ERR,
  d.ABORT_ERR,
  d.URL_MISMATCH_ERR,
  d.QUOTA_EXCEEDED_ERR,
  d.TIMEOUT_ERR,
  d.INVALID_NODE_TYPE_ERR,
  d.DATA_CLONE_ERR,
];

console.log("statics:", statics.join(","));
console.log("instances:", instances.join(","));
console.log("all match:", statics.every((v, i) => v === i + 1 && instances[i] === v));
console.log("instance props:", d.name, d.message, d.code, d.code === DOMException.NOT_FOUND_ERR);
console.log("toStringTag:", d[Symbol.toStringTag]);
console.log(
  "other codes:",
  new DOMException().code,
  new DOMException("aborted", "AbortError").code === DOMException.ABORT_ERR,
  new DOMException("bad syntax", "SyntaxError").code === DOMException.SYNTAX_ERR,
  new DOMException("timed out", "TimeoutError").code === DOMException.TIMEOUT_ERR,
  new DOMException("clone", "DataCloneError").code === DOMException.DATA_CLONE_ERR,
);
