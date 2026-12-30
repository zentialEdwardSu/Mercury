/* Watch X11 root substructure events, never touch/key events or logs. */
typedef unsigned long Xid;
typedef union {
    long pad[24];
    struct { int type; unsigned long serial; int sent; void *display; Xid parent, child; } e;
    struct { int type; unsigned long serial; int sent; void *display; Xid window, message;
             int format; long data[5]; } client;
} XEvent;
typedef struct {
    int x,y,width,height,border,depth;
    void *visual;
    Xid root;
    int klass,bit_gravity,win_gravity,backing_store;
    unsigned long backing_planes,backing_pixel;
    int save_under;
    Xid colormap;
    int map_installed,map_state;
    long reserved[12];
} WinInfo;
extern void *XOpenDisplay(const char *);
extern int XCloseDisplay(void *);
extern Xid XDefaultRootWindow(void *);
extern int XConnectionNumber(void *);
extern int XSelectInput(void *, Xid, long);
extern int XPending(void *);
extern int XNextEvent(void *, XEvent *);
extern int XQueryTree(void *,Xid,Xid *,Xid *,Xid **,unsigned *);
extern int XFetchName(void *,Xid,char **);
extern int XGetWindowAttributes(void *,Xid,WinInfo *);
extern int XFree(void *);
extern Xid XInternAtom(void *,const char *,int);
extern int XSendEvent(void *,Xid,int,long,XEvent *);
extern int XSync(void *,int);
extern void *g_io_channel_unix_new(int);
extern void g_io_channel_unref(void *);
extern unsigned g_io_add_watch(void *,int,int (*)(void *,int,void *),void *);
extern unsigned g_timeout_add(unsigned,int (*)(void *),void *);
extern int g_source_remove(unsigned);
extern void gdk_error_trap_push(void);
extern int gdk_error_trap_pop(void);
extern char *strstr(const char *,const char *);

static void *display;
static Xid root, sheet;
static unsigned pending;
static int active;
static WinInfo area;
static void show_controls(void);
static void dismiss_controls(void);
static void launch_peer(void);
static void close_failed(void);
static Xid closing;
static unsigned deadline;
static unsigned generation;

static int is_sheet(const char *title) {
    return title && strstr(title,"_N:overlay_") &&
           strstr(title,"_A:Share Options_owner:com.lab126.KPPMainApp_");
}

static void forget_sheet(void) {
    ++generation;
    if (deadline) {g_source_remove(deadline); deadline=0;}
    closing=0;
    if (pending) {g_source_remove(pending); pending=0;}
    if (active) dismiss_controls();
    active=0;
    sheet=0;
}

static int get_info(Xid id, WinInfo *out) {
    /* The system may remove a transient window between MapNotify and lookup. */
    gdk_error_trap_push();
    int ok = XGetWindowAttributes(display,id,out);
    int err = gdk_error_trap_pop();
    return !err && ok && out->map_state==2 && out->width>=600 &&
           out->height>=100 && out->x>=0 && out->y>=180;
}

static int after_map(void *unused) {
    (void)unused;
    pending=0;
    if (sheet && get_info(sheet,&area)) {
        active=1;
        show_controls();
    }
    return 0;
}

static int matches(Xid id) {
    char *title=0;
    gdk_error_trap_push();
    int ok=XFetchName(display,id,&title);
    int err=gdk_error_trap_pop();
    int match=!err && ok && is_sheet(title);
    if (title) XFree(title);
    return match;
}

static void consider(Xid id) {
    if (!id || id==sheet) return;
    WinInfo info;
    if (!matches(id) || !get_info(id,&info)) return;
    forget_sheet();
    sheet=id;
    pending=g_timeout_add(180,after_map,0);
}

static int dispatch_x(void *ch,int condition,void *user) {
    (void)ch; (void)user;
    if (condition & (8|16|32)) { gtk_main_quit(); return 0; }
    while (XPending(display)) {
        XEvent ev = {0};
        XNextEvent(display,&ev);
        Xid id=ev.e.child;
        if (ev.e.type==19) consider(id); /* MapNotify */
        else if (id && id==sheet && (ev.e.type==17 || ev.e.type==18)) {
            int requested=closing==id;
            forget_sheet();
            if (requested) launch_peer();
        }
        else if (id==sheet && active && ev.e.type==22) {
            WinInfo next;
            if (get_info(sheet,&next) &&
                (next.x!=area.x || next.y!=area.y || next.width!=area.width)) {
                area.x=next.x;
                area.y=next.y;
                area.width=next.width;
                show_controls();
            }
        }
    }
    return 1;
}

static int close_timeout(void *unused) {
    (void)unused;
    deadline=0;
    dispatch_x(0,1,0);
    if (closing && closing==sheet) {
        closing=0;
        if (matches(sheet) && get_info(sheet,&area)) {
            active=1;
            close_failed();
        }
    }
    return 0;
}

/* Ask the owner to cancel the dialog. Never unmap the window behind its back. */
static void request_close(void) {
    if (!sheet || closing || !matches(sheet) || !get_info(sheet,&area)) return;
    XEvent ev = {0};
    ev.client.type=33;
    ev.client.window=sheet;
    ev.client.display=display;
    ev.client.message=XInternAtom(display,"WM_PROTOCOLS",0);
    ev.client.format=32;
    ev.client.data[0]=XInternAtom(display,"WM_DELETE_WINDOW",0);
    for (int i=1;i<5;++i) ev.client.data[i]=0;
    gdk_error_trap_push();
    int sent=XSendEvent(display,sheet,0,0,&ev);
    XSync(display,0);
    int error=gdk_error_trap_pop();
    if (sent && !error) {
        closing=sheet;
        deadline=g_timeout_add(1400,close_timeout,0);
    } else if (matches(sheet) && get_info(sheet,&area)) {
        active=1;
        close_failed();
    }
    /* XSync may already have moved UnmapNotify into the client queue. */
    dispatch_x(0,1,0);
}

static int watch_start(void) {
    display=XOpenDisplay(0);
    if (!display) return 0;
    root=XDefaultRootWindow(display);
    XSelectInput(display,root,1L<<19); /* SubstructureNotifyMask */
    void *channel=g_io_channel_unix_new(XConnectionNumber(display));
    g_io_add_watch(channel,1|8|16|32,dispatch_x,0);
    g_io_channel_unref(channel);
    Xid a,b,*kids=0;
    unsigned n=0;
    if (XQueryTree(display,root,&a,&b,&kids,&n)) {
        for (unsigned i=n;i>0 && !sheet;i--) consider(kids[i-1]);
        if (kids) XFree(kids);
    }
    dispatch_x(0,1,0);
    return 1;
}
