// Minimal native HTTP/1.1 host for the wasm2c translation of the lean
// adapter's core module. One instance per worker thread, one request at a
// time per instance, only the wasi imports the fast path uses.
#define _GNU_SOURCE
#include <arpa/inet.h>
#include <errno.h>
#include <fcntl.h>
#include <netinet/in.h>
#include <netinet/tcp.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/epoll.h>
#include <sys/socket.h>
#include <time.h>
#include <unistd.h>
#include "lean.h"
#include "wasm-rt.h"

void instantiate_all(w2c_lean*, void*);

typedef struct {
  w2c_lean inst;
  // current request
  const char *method; size_t method_len;
  const char *target; size_t target_len;
  const char *headers; size_t headers_len;  // raw header block
  const char *body; size_t body_len;
  int body_read;
  // current response
  int status;
  char *rh; size_t rh_len, rh_cap;
  char *rb; size_t rb_len, rb_cap;
} Host;

#define HT(x) w2c_wasi0x3Ahttp0x2Ftypes0x4000x2E20x2E12_##x
#define HTS struct w2c_wasi0x3Ahttp0x2Ftypes0x4000x2E20x2E12
#define H(p) ((Host *)(p))

static inline u8 *mem(Host *h) { return w2c_lean_memory(&h->inst)->data; }
static inline void w32(Host *h, u32 at, u32 v) { memcpy(mem(h) + at, &v, 4); }
static inline void w64(Host *h, u32 at, u64 v) { memcpy(mem(h) + at, &v, 8); }
static inline u32 r32(Host *h, u32 at) { u32 v; memcpy(&v, mem(h) + at, 4); return v; }
static u32 put(Host *h, const char *s, size_t n) {
  if (!n) return 1;
  u32 p = w2c_lean_cabi_realloc(&h->inst, 0, 0, 1, (u32)n);
  memcpy(mem(h) + p, s, n);
  return p;
}
static void append(char **buf, size_t *len, size_t *cap, const void *s, size_t n) {
  if (*len + n > *cap) { *cap = (*len + n) * 2 + 256; *buf = realloc(*buf, *cap); }
  memcpy(*buf + *len, s, n); *len += n;
}

void HT(0x5Bmethod0x5Dincoming0x2Drequest0x2Epath0x2Dwith0x2Dquery)(HTS *p, u32 self, u32 ret) {
  Host *h = H(p);
  u32 s = put(h, h->target, h->target_len);
  mem(h)[ret] = 1; w32(h, ret + 4, s); w32(h, ret + 8, (u32)h->target_len);
}
void HT(0x5Bmethod0x5Dincoming0x2Drequest0x2Emethod)(HTS *p, u32 self, u32 ret) {
  Host *h = H(p);
  static const char *names[] = {"GET", "HEAD", "POST", "PUT", "DELETE", "CONNECT", "OPTIONS", "TRACE", "PATCH"};
  for (int i = 0; i < 9; i++)
    if (strlen(names[i]) == h->method_len && !memcmp(names[i], h->method, h->method_len)) { mem(h)[ret] = (u8)i; return; }
  u32 s = put(h, h->method, h->method_len);
  mem(h)[ret] = 9; w32(h, ret + 4, s); w32(h, ret + 8, (u32)h->method_len);
}
u32 HT(0x5Bmethod0x5Dincoming0x2Drequest0x2Eheaders)(HTS *p, u32 self) { return 2; }
void HT(0x5Bmethod0x5Dfields0x2Eentries)(HTS *p, u32 self, u32 ret) {
  Host *h = H(p);
  u32 count = 0;
  for (size_t i = 0; i + 1 < h->headers_len; i++) if (h->headers[i] == '\r' && h->headers[i + 1] == '\n') count++;
  u32 list = count ? w2c_lean_cabi_realloc(&h->inst, 0, 0, 4, count * 16) : 4;
  const char *line = h->headers, *end = h->headers + h->headers_len;
  u32 n = 0;
  while (line < end) {
    const char *eol = memmem(line, end - line, "\r\n", 2);
    if (!eol) break;
    const char *colon = memchr(line, ':', eol - line);
    if (colon) {
      const char *v = colon + 1; while (v < eol && *v == ' ') v++;
      u32 name = put(h, line, colon - line);
      for (u32 i = 0; i < (u32)(colon - line); i++) { u8 *c = mem(h) + name + i; if (*c >= 'A' && *c <= 'Z') *c += 32; }
      u32 value = put(h, v, eol - v);
      w32(h, list + n * 16, name); w32(h, list + n * 16 + 4, (u32)(colon - line));
      w32(h, list + n * 16 + 8, value); w32(h, list + n * 16 + 12, (u32)(eol - v));
      n++;
    }
    line = eol + 2;
  }
  w32(h, ret, list); w32(h, ret + 4, n);
}
void HT(0x5Bmethod0x5Dincoming0x2Drequest0x2Econsume)(HTS *p, u32 self, u32 ret) { mem(H(p))[ret] = 0; w32(H(p), ret + 4, 3); }
void HT(0x5Bmethod0x5Dincoming0x2Dbody0x2Estream)(HTS *p, u32 self, u32 ret) { mem(H(p))[ret] = 0; w32(H(p), ret + 4, 4); }
void w2c_wasi0x3Aio0x2Fstreams0x4000x2E20x2E12_0x5Bmethod0x5Dinput0x2Dstream0x2Eblocking0x2Dread(struct w2c_wasi0x3Aio0x2Fstreams0x4000x2E20x2E12 *p, u32 self, u64 len, u32 ret) {
  Host *h = H(p);
  if (h->body_read || !h->body_len) { mem(h)[ret] = 1; mem(h)[ret + 4] = 1; return; }  // closed
  h->body_read = 1;
  u32 s = put(h, h->body, h->body_len);
  mem(h)[ret] = 0; w32(h, ret + 4, s); w32(h, ret + 8, (u32)h->body_len);
}
void HT(0x5Bstatic0x5Dfields0x2Efrom0x2Dlist)(HTS *p, u32 list, u32 len, u32 ret) {
  Host *h = H(p);
  h->rh_len = 0;
  for (u32 i = 0; i < len; i++) {
    u32 e = list + i * 16;
    u32 np = r32(h, e), nl = r32(h, e + 4), vp = r32(h, e + 8), vl = r32(h, e + 12);
    append(&h->rh, &h->rh_len, &h->rh_cap, mem(h) + np, nl);
    append(&h->rh, &h->rh_len, &h->rh_cap, ": ", 2);
    append(&h->rh, &h->rh_len, &h->rh_cap, mem(h) + vp, vl);
    append(&h->rh, &h->rh_len, &h->rh_cap, "\r\n", 2);
  }
  mem(h)[ret] = 0; w32(h, ret + 4, 5);
}
u32 HT(0x5Bconstructor0x5Doutgoing0x2Dresponse)(HTS *p, u32 fields) { H(p)->status = 200; return 6; }
u32 HT(0x5Bmethod0x5Doutgoing0x2Dresponse0x2Eset0x2Dstatus0x2Dcode)(HTS *p, u32 self, u32 code) { H(p)->status = (int)code; return 0; }
void HT(0x5Bmethod0x5Doutgoing0x2Dresponse0x2Ebody)(HTS *p, u32 self, u32 ret) { mem(H(p))[ret] = 0; w32(H(p), ret + 4, 7); }
void HT(0x5Bmethod0x5Doutgoing0x2Dbody0x2Ewrite)(HTS *p, u32 self, u32 ret) { mem(H(p))[ret] = 0; w32(H(p), ret + 4, 8); }
void HT(0x5Bstatic0x5Dresponse0x2Doutparam0x2Eset)(HTS *p, u32 a, u32 b, u32 c, u32 d, u64 e, u32 f, u32 g, u32 i, u32 j) {}
void w2c_wasi0x3Aio0x2Fstreams0x4000x2E20x2E12_0x5Bmethod0x5Doutput0x2Dstream0x2Eblocking0x2Dwrite0x2Dand0x2Dflush(struct w2c_wasi0x3Aio0x2Fstreams0x4000x2E20x2E12 *p, u32 self, u32 ptr, u32 len, u32 ret) {
  Host *h = H(p);
  append(&h->rb, &h->rb_len, &h->rb_cap, mem(h) + ptr, len);
  mem(h)[ret] = 0;
}
void HT(0x5Bstatic0x5Doutgoing0x2Dbody0x2Efinish)(HTS *p, u32 body, u32 has, u32 trailers, u32 ret) { mem(H(p))[ret] = 0; }
#define DROP(name) void name(void *p, u32 handle) {}
void HT(0x5Bresource0x2Ddrop0x5Dfields)(HTS *p, u32 x) {}
void HT(0x5Bresource0x2Ddrop0x5Dincoming0x2Dbody)(HTS *p, u32 x) {}
void HT(0x5Bresource0x2Ddrop0x5Dincoming0x2Drequest)(HTS *p, u32 x) {}
void HT(0x5Bresource0x2Ddrop0x5Doutgoing0x2Dbody)(HTS *p, u32 x) {}
void HT(0x5Bresource0x2Ddrop0x5Doutgoing0x2Dresponse)(HTS *p, u32 x) {}
void HT(0x5Bresource0x2Ddrop0x5Dresponse0x2Doutparam)(HTS *p, u32 x) {}
void w2c_wasi0x3Aio0x2Fstreams0x4000x2E20x2E12_0x5Bresource0x2Ddrop0x5Dinput0x2Dstream(struct w2c_wasi0x3Aio0x2Fstreams0x4000x2E20x2E12 *p, u32 x) {}
void w2c_wasi0x3Aio0x2Fstreams0x4000x2E20x2E12_0x5Bresource0x2Ddrop0x5Doutput0x2Dstream(struct w2c_wasi0x3Aio0x2Fstreams0x4000x2E20x2E12 *p, u32 x) {}
void w2c_wasi0x3Aio0x2Fpoll0x4000x2E20x2E12_0x5Bresource0x2Ddrop0x5Dpollable(struct w2c_wasi0x3Aio0x2Fpoll0x4000x2E20x2E12 *p, u32 x) {}
void w2c_wasi0x3Arandom0x2Finsecure0x2Dseed0x4000x2E20x2E12_insecure0x2Dseed(struct w2c_wasi0x3Arandom0x2Finsecure0x2Dseed0x4000x2E20x2E12 *p, u32 ret) {
  w64(H(p), ret, 0x9e3779b97f4a7c15ull ^ (u64)(uintptr_t)p); w64(H(p), ret + 8, 0xc2b2ae3d27d4eb4full);
}
void w2c_wasi0x3Acli0x2Fenvironment0x4000x2E20x2E0_get0x2Denvironment(struct w2c_wasi0x3Acli0x2Fenvironment0x4000x2E20x2E0 *p, u32 ret) { w32(H(p), ret, 4); w32(H(p), ret + 4, 0); }
u64 w2c_wasi0x3Aclocks0x2Fmonotonic0x2Dclock0x4000x2E20x2E0_now(struct w2c_wasi0x3Aclocks0x2Fmonotonic0x2Dclock0x4000x2E20x2E0 *p) {
  struct timespec t; clock_gettime(CLOCK_MONOTONIC, &t); return (u64)t.tv_sec * 1000000000ull + t.tv_nsec;
}
void w2c_wasi0x3Aclocks0x2Fwall0x2Dclock0x4000x2E20x2E0_now(struct w2c_wasi0x3Aclocks0x2Fwall0x2Dclock0x4000x2E20x2E0 *p, u32 ret) {
  struct timespec t; clock_gettime(CLOCK_REALTIME, &t); w64(H(p), ret, (u64)t.tv_sec); w32(H(p), ret + 8, (u32)t.tv_nsec);
}
u32 w2c_wasi0x3Acli0x2Fstderr0x4000x2E20x2E0_get0x2Dstderr(struct w2c_wasi0x3Acli0x2Fstderr0x4000x2E20x2E0 *p) { return 9; }
void w2c_wasi0x3Aio0x2Fstreams0x4000x2E20x2E0_0x5Bmethod0x5Doutput0x2Dstream0x2Echeck0x2Dwrite(struct w2c_wasi0x3Aio0x2Fstreams0x4000x2E20x2E0 *p, u32 self, u32 ret) { mem(H(p))[ret] = 0; w64(H(p), ret + 8, 65536); }
void w2c_wasi0x3Aio0x2Fstreams0x4000x2E20x2E0_0x5Bmethod0x5Doutput0x2Dstream0x2Ewrite(struct w2c_wasi0x3Aio0x2Fstreams0x4000x2E20x2E0 *p, u32 self, u32 ptr, u32 len, u32 ret) {
  fwrite(mem(H(p)) + ptr, 1, len, stderr); mem(H(p))[ret] = 0;
}
void w2c_wasi0x3Aio0x2Fstreams0x4000x2E20x2E0_0x5Bmethod0x5Doutput0x2Dstream0x2Eblocking0x2Dflush(struct w2c_wasi0x3Aio0x2Fstreams0x4000x2E20x2E0 *p, u32 self, u32 ret) { mem(H(p))[ret] = 0; }
void w2c_wasi0x3Aio0x2Fstreams0x4000x2E20x2E0_0x5Bresource0x2Ddrop0x5Doutput0x2Dstream(struct w2c_wasi0x3Aio0x2Fstreams0x4000x2E20x2E0 *p, u32 x) {}

// ---------------------------------------------------------------- server
static int port = 18200, static_mode = 0;
typedef struct { int fd; size_t len, cap; char *buf; } Conn;

static const char *reason(int s) {
  switch (s) { case 200: return "OK"; case 302: return "Found"; case 404: return "Not Found"; case 405: return "Method Not Allowed"; case 418: return "I'm a teapot"; case 500: return "Internal Server Error"; default: return "Status"; }
}
static void send_all(int fd, const char *b, size_t n) {
  while (n) { ssize_t w = send(fd, b, n, MSG_NOSIGNAL); if (w <= 0) { if (errno == EAGAIN) continue; return; } b += w; n -= w; }
}
// Returns bytes consumed, or 0 if the request is incomplete.
static size_t serve(Host *h, Conn *c, char **out, size_t *out_len, size_t *out_cap) {
  char *end = memmem(c->buf, c->len, "\r\n\r\n", 4);
  if (!end) return 0;
  char *sp1 = memchr(c->buf, ' ', end - c->buf);
  char *sp2 = sp1 ? memchr(sp1 + 1, ' ', end - sp1 - 1) : NULL;
  char *eol = memmem(c->buf, end - c->buf + 2, "\r\n", 2);
  if (!sp1 || !sp2 || !eol) return c->len;
  size_t body_len = 0;
  for (char *l = eol + 2; l < end;) {
    char *e = memmem(l, end + 2 - l, "\r\n", 2);
    if (e - l > 15 && !strncasecmp(l, "content-length:", 15)) body_len = strtoul(l + 15, NULL, 10);
    l = e + 2;
  }
  size_t total = (end + 4 - c->buf) + body_len;
  if (c->len < total) return 0;
  char head[128];
  if (static_mode) {
    static const char r[] = "HTTP/1.1 200 OK\r\ncontent-type: text/plain; charset=utf-8\r\ncontent-length: 13\r\n\r\nHello, World!";
    append(out, out_len, out_cap, r, sizeof r - 1);
    return total;
  }
  h->method = c->buf; h->method_len = sp1 - c->buf;
  h->target = sp1 + 1; h->target_len = sp2 - sp1 - 1;
  h->headers = eol + 2; h->headers_len = end + 2 - (eol + 2);
  h->body = end + 4; h->body_len = body_len; h->body_read = 0;
  h->status = 500; h->rh_len = 0; h->rb_len = 0;
  w2c_lean_wasi0x3Ahttp0x2Fincoming0x2Dhandler0x4000x2E20x2E120x23handle(&h->inst, 1, 10);
  int n = snprintf(head, sizeof head, "HTTP/1.1 %d %s\r\n", h->status, reason(h->status));
  append(out, out_len, out_cap, head, n);
  append(out, out_len, out_cap, h->rh, h->rh_len);
  n = snprintf(head, sizeof head, "content-length: %zu\r\n\r\n", h->rb_len);
  append(out, out_len, out_cap, head, n);
  append(out, out_len, out_cap, h->rb, h->rb_len);
  return total;
}

static void *worker(void *arg) {
  Host *h = calloc(1, sizeof *h);
  if (arg) wasm_rt_init_thread();
  if (!static_mode) instantiate_all(&h->inst, h);
  int ls = socket(AF_INET, SOCK_STREAM | SOCK_NONBLOCK, 0), one = 1;
  setsockopt(ls, SOL_SOCKET, SO_REUSEADDR, &one, sizeof one);
  setsockopt(ls, SOL_SOCKET, SO_REUSEPORT, &one, sizeof one);
  struct sockaddr_in a = {.sin_family = AF_INET, .sin_port = htons(port), .sin_addr.s_addr = htonl(INADDR_LOOPBACK)};
  if (bind(ls, (struct sockaddr *)&a, sizeof a) || listen(ls, 1024)) { perror("bind/listen"); exit(1); }
  int ep = epoll_create1(0);
  struct epoll_event ev = {.events = EPOLLIN, .data.ptr = NULL}, evs[256];
  epoll_ctl(ep, EPOLL_CTL_ADD, ls, &ev);
  char *out = NULL; size_t out_len = 0, out_cap = 0;
  for (;;) {
    int n = epoll_wait(ep, evs, 256, -1);
    for (int i = 0; i < n; i++) {
      Conn *c = evs[i].data.ptr;
      if (!c) {
        for (;;) {
          int fd = accept4(ls, NULL, NULL, SOCK_NONBLOCK);
          if (fd < 0) break;
          setsockopt(fd, IPPROTO_TCP, TCP_NODELAY, &one, sizeof one);
          Conn *nc = calloc(1, sizeof *nc); nc->fd = fd; nc->cap = 8192; nc->buf = malloc(nc->cap);
          struct epoll_event e = {.events = EPOLLIN, .data.ptr = nc};
          epoll_ctl(ep, EPOLL_CTL_ADD, fd, &e);
        }
        continue;
      }
      if (c->len == c->cap) { c->cap *= 2; c->buf = realloc(c->buf, c->cap); }
      ssize_t r = recv(c->fd, c->buf + c->len, c->cap - c->len, 0);
      if (r <= 0) {
        if (r < 0 && errno == EAGAIN) continue;
        close(c->fd); free(c->buf); free(c); continue;
      }
      c->len += r;
      out_len = 0;
      size_t used;
      while (c->len && (used = serve(h, c, &out, &out_len, &out_cap))) {
        memmove(c->buf, c->buf + used, c->len - used); c->len -= used;
      }
      if (out_len) send_all(c->fd, out, out_len);
    }
  }
  return NULL;
}

int main(int argc, char **argv) {
  int threads = 4;
  for (int i = 1; i < argc; i++) {
    if (!strcmp(argv[i], "--port")) port = atoi(argv[++i]);
    else if (!strcmp(argv[i], "--addr")) port = atoi(strrchr(argv[++i], ':') + 1);
    else if (!strcmp(argv[i], "--threads")) threads = atoi(argv[++i]);
    else if (!strcmp(argv[i], "--static")) static_mode = 1;
  }
  wasm_rt_init();
  pthread_t t;
  for (int i = 1; i < threads; i++) pthread_create(&t, NULL, worker, (void *)1);
  worker(NULL);
}
