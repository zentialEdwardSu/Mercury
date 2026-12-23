/* Scribe floating controls. GTK owns the buttons, Cairo paints at device DPI. */
extern int gtk_init_check(int *,char ***);
extern void gtk_main(void);
extern void gtk_main_quit(void);
extern void *gtk_window_new(int);
extern void gtk_window_set_title(void *,const char *);
extern void gtk_window_set_role(void *,const char *);
extern void gtk_window_set_modal(void *,int);
extern void gtk_window_set_accept_focus(void *,int);
extern void gtk_window_set_decorated(void *,int);
extern void gtk_window_set_resizable(void *,int);
extern void gtk_window_move(void *,int,int);
extern void gtk_window_set_position(void *,int);
extern void *gtk_hbox_new(int,int);
extern void gtk_box_pack_start(void *,void *,int,int,unsigned);
extern void *gtk_button_new(void);
extern void gtk_button_set_relief(void *,int);
extern void gtk_container_add(void *,void *);
extern void *gtk_drawing_area_new(void);
extern void *gtk_widget_get_window(void *);
extern void *gtk_widget_get_accessible(void *);
extern void gtk_widget_set_size_request(void *,int,int);
extern void gtk_widget_show_all(void *);
extern void gtk_widget_hide(void *);
extern void gtk_widget_queue_draw(void *);
extern void gtk_widget_set_sensitive(void *,int);
extern void atk_object_set_name(void *,const char *);
extern unsigned long g_signal_connect_data(void *,const char *,void (*)(void),void *,void *,int);
extern int g_spawn_command_line_async(const char *,void *);
extern void g_object_unref(void *);
extern void *gdk_cairo_create(void *);
extern void cairo_destroy(void *);
extern void cairo_set_source_rgb(void *,double,double,double);
extern void cairo_set_line_width(void *,double);
extern void cairo_set_line_cap(void *,int);
extern void cairo_set_line_join(void *,int);
extern void cairo_paint(void *);
extern void cairo_move_to(void *,double,double);
extern void cairo_line_to(void *,double,double);
extern void cairo_rectangle(void *,double,double,double,double);
extern void cairo_stroke(void *);
extern void *pango_cairo_create_layout(void *);
extern void pango_cairo_show_layout(void *,void *);
extern void *pango_font_description_from_string(const char *);
extern void pango_font_description_set_absolute_size(void *,double);
extern void pango_font_description_free(void *);
extern void pango_layout_set_font_description(void *,void *);
extern void pango_layout_set_text(void *,const char *,int);
extern void pango_layout_set_width(void *,int);
extern void pango_layout_set_ellipsize(void *,int);
extern void pango_layout_set_single_paragraph_mode(void *,int);
extern void *g_malloc0(unsigned long);
extern void *g_thread_new(const char *,void *(*)(void *),void *);
extern void g_thread_unref(void *);
extern unsigned g_idle_add(int (*)(void *),void *);
extern void gdk_display_sync(void *);
extern void *gdk_display_get_default(void);
extern void pango_layout_get_pixel_size(void *,int *,int *);
extern int strcmp(const char *,const char *);
extern char *getenv(const char *);
extern int puts(const char *);
extern int dup2(int,int);
extern int fflush(void *);
extern int XGetWindowProperty(void *,unsigned long,unsigned long,long,long,int,unsigned long,unsigned long *,int *,unsigned long *,unsigned long *,unsigned char **);
#include "watch.h"
#include "source.h"
#include "handoff.h"

#define connect_signal(obj,s,f,data) g_signal_connect_data(obj,s,(void (*)(void))f,data,0,0)
enum { PRIMARY, CLOSE, NOTICE };
typedef struct { int type,width,height,pressed; void *canvas; const char *label; } Control;
static Control send={PRIMARY,1220,164,0,0,"Mercury"};
static Control close_button={CLOSE,164,164,0,0,"关闭悬浮面板"};
static Control notice={NOTICE,580,130,0,0,"Mercury 悬浮已开启"};
static void *window,*send_button;
static Hint *current,*handoff;
static int checking;
static unsigned queried;
static unsigned reveal;
static int failed;
static const char *detail;
static const char *kinds[]={"unknown","notebook","original","kfx","azw","unsupported"};

static int managed;
static void report(const char *msg) {
    if (!managed) { puts(msg); fflush(0); }
}

static void line(void *c,int x,int y,int a,int b) {
    cairo_move_to(c,x,y); cairo_line_to(c,a,b); cairo_stroke(c);
}

static void text(void *c,const char *s,int x,int y,int pixels,int limit) {
    void *layout=pango_cairo_create_layout(c);
    void *font=pango_font_description_from_string("Sans Bold");
    pango_font_description_set_absolute_size(font,pixels*1024.0);
    pango_layout_set_font_description(layout,font);
    if (limit) {
        pango_layout_set_single_paragraph_mode(layout,1);
        pango_layout_set_width(layout,limit*1024);
        pango_layout_set_ellipsize(layout,2);
    }
    pango_layout_set_text(layout,s,-1);
    int w,h;
    pango_layout_get_pixel_size(layout,&w,&h);
    cairo_move_to(c,x-w/2,y-h/2);
    pango_cairo_show_layout(c,layout);
    pango_font_description_free(font);
    g_object_unref(layout);
}

static int paint(void *widget,void *event,void *payload) {
    (void)event;
    Control *ctl=payload;
    void *c=gdk_cairo_create(gtk_widget_get_window(widget));
    double bg=(ctl->type==CLOSE) ^ ctl->pressed;
    cairo_set_source_rgb(c,bg,bg,bg); cairo_paint(c);
    cairo_set_source_rgb(c,1-bg,1-bg,1-bg);
    cairo_set_line_cap(c,1);
    cairo_set_line_join(c,1);
    if (bg) {
        cairo_set_line_width(c,4);
        cairo_rectangle(c,2,2,ctl->width-4,ctl->height-4); cairo_stroke(c);
    }
    cairo_set_line_width(c,6);
    if (ctl->type==CLOSE) {
        line(c,59,59,105,105); line(c,59,105,105,59);
    } else if (ctl->type==PRIMARY) {
        /* Phone, incoming arrow and home indicator. */
        cairo_set_line_width(c,5);
        cairo_move_to(c,68,63); cairo_line_to(c,68,49);
        cairo_line_to(c,113,49); cairo_line_to(c,113,115);
        cairo_line_to(c,68,115); cairo_line_to(c,68,98); cairo_stroke(c);
        line(c,85,105,96,105); line(c,40,80,90,80);
        line(c,77,67,90,80); line(c,77,93,90,80);
        text(c,ctl->label,244,82,48,0);
        cairo_set_line_width(c,2); line(c,386,30,386,134);
        text(c,detail,803,82,38,766);
    } else text(c,ctl->label,290,65,44,0);
    cairo_destroy(c);
    return 1;
}

static void pressed(void *b,void *payload) {
    (void)b; Control *ctl=payload;
    ctl->pressed=1; gtk_widget_queue_draw(ctl->canvas);
}
static void released(void *b,void *payload) {
    (void)b; Control *ctl=payload;
    ctl->pressed=0; gtk_widget_queue_draw(ctl->canvas);
}
static void dismiss_controls(void) {
    active=0;
    if (reveal) { g_source_remove(reveal); reveal=0; }
    gtk_widget_hide(window);
    /* Keep the sheet ID until UnmapNotify. This prevents re-opening on ×. */
}
static int on_delete(void *w,void *event,void *data) {
    (void)w; (void)event; (void)data;
    dismiss_controls();
    return 1;
}
static void launch_peer(void) {
    Hint *task=handoff;
    handoff=0;
    if (!task || task->epoch+1!=generation) { g_free(task); return; }
    if (publish_share(task)) {
        int ok=g_spawn_command_line_async("/var/local/kmc/bin/kpm launch mercury",0);
        report(ok ? "mercury requested" : "launch failed");
    } else report("share handoff failed");
    g_free(task);
}

static int checked_source(void *data) {
    Hint *fresh=data;
    if (!active || fresh->epoch!=generation || !checking) {
        g_free(fresh);
        return 0;
    }
    checking=0;
    if (!same_source(current,fresh) || !sheet || !matches(sheet) || !get_info(sheet,&area)) {
        g_free(fresh);
        failed=1;
        detail="文档已变化，请重新打开分享";
        gtk_widget_set_sensitive(send_button,0);
        gtk_widget_queue_draw(send.canvas);
        return 0;
    }
    g_free(handoff);
    handoff=fresh;
    dismiss_controls();
    gdk_display_sync(gdk_display_get_default());
    request_close();
    return 0;
}

static void *recheck_source(void *data) {
    read_source(data);
    g_idle_add(checked_source,data);
    return 0;
}

static void clicked(void *b,void *payload) {
    (void)b;
    if (!active) return;
    if (payload!=&send) {
        checking=0;
        dismiss_controls();
        report("stock controls retained");
        return;
    }
    if (checking || failed || !confirmed_source(current) || current->epoch!=generation) return;
    checking=1;
    gtk_widget_set_sensitive(send_button,0);
    detail="正在核对…";
    gtk_widget_queue_draw(send.canvas);
    Hint *h=g_malloc0(sizeof *h);
    h->epoch=generation;
    g_thread_unref(g_thread_new("recheck",recheck_source,h));
}
static int update_hint(void *data) {
    Hint *h=data;
    if (!active || h->epoch!=generation || failed) { g_free(h); return 0; }
    g_free(current);
    current=h;
    detail=confirmed_source(h) ? h->name : "无法确认当前文档";
    gtk_widget_set_sensitive(send_button,confirmed_source(h));
    if (reveal) { g_source_remove(reveal); reveal=0; }
    gtk_window_set_role(window,kinds[h->kind]);
    show_controls();
    return 0;
}
static void *lookup(void *data) {
    read_source(data);
    g_idle_add(update_hint,data);
    return 0;
}
static int reveal_pending(void *unused) {
    (void)unused;
    reveal=0;
    if (active) show_controls();
    return 0;
}
static void show_controls(void) {
    if (queried!=generation) {
        queried=generation;
        failed=0;
        checking=0;
        g_free(current); current=0;
        g_free(handoff); handoff=0;
        detail="正在确认当前文档…";
        gtk_widget_set_sensitive(send_button,0);
        gtk_window_set_role(window,"checking");
        /* Render the correct hint on the first e-ink refresh when possible. */
        reveal=g_timeout_add(350,reveal_pending,0);
        Hint *h=g_malloc0(sizeof *h);
        h->epoch=generation;
        g_thread_unref(g_thread_new("source",lookup,h));
    }
    if (reveal) return;
    send.pressed=close_button.pressed=0;
    gtk_window_move(window,area.x+(area.width-1412)/2,area.y-204);
    gtk_widget_show_all(window);
    gtk_widget_queue_draw(send.canvas);
    report("share controls shown");
}
static void close_failed(void) {
    g_free(handoff); handoff=0;
    checking=0;
    detail="系统分享菜单未关闭";
    gtk_widget_set_sensitive(send_button,confirmed_source(current));
    show_controls();
}
static void *canvas(Control *ctl) {
    ctl->canvas=gtk_drawing_area_new();
    gtk_widget_set_size_request(ctl->canvas,ctl->width,ctl->height);
    connect_signal(ctl->canvas,"expose-event",paint,ctl);
    return ctl->canvas;
}
static void add_button(void *box,Control *ctl) {
    void *b=gtk_button_new();
    if (ctl==&send) send_button=b;
    gtk_button_set_relief(b,2);
    gtk_container_add(b,canvas(ctl));
    atk_object_set_name(gtk_widget_get_accessible(b),ctl->label);
    connect_signal(b,"pressed",pressed,ctl);
    connect_signal(b,"released",released,ctl);
    connect_signal(b,"clicked",clicked,ctl);
    gtk_box_pack_start(box,b,0,0,0);
}
static int quit(void *unused) { (void)unused; gtk_main_quit(); return 0; }

/* Diagnostics report a fixed category, never the path or book metadata. */
static int panel_type(void) {
    void *d=XOpenDisplay(0);
    if (!d) return 2;
    Xid a,b,*kids=0,role=XInternAtom(d,"WM_WINDOW_ROLE",0);
    unsigned n=0;
    const char *result="hidden";
    gdk_error_trap_push();
    if (XQueryTree(d,XDefaultRootWindow(d),&a,&b,&kids,&n)) {
        for (unsigned i=0;i<n;++i) {
            char *title=0;
            WinInfo info;
            if (XFetchName(d,kids[i],&title) && title && strstr(title,"_A:KSSharePeer_ID:io.peerconnection.share") &&
                XGetWindowAttributes(d,kids[i],&info) && info.map_state==2) {
                unsigned char *raw=0;
                unsigned long type,len,left;
                int format;
                result="checking";
                if (!XGetWindowProperty(d,kids[i],role,0,8,0,0,&type,&format,&len,&left,&raw) && raw && format==8)
                    for (unsigned k=0;k<sizeof kinds/sizeof *kinds;++k)
                        if (!strcmp((char *)raw,kinds[k])) result=kinds[k];
                if (raw) XFree(raw);
            }
            if (title) XFree(title);
        }
        if (kids) XFree(kids);
    }
    gdk_error_trap_pop();
    XCloseDisplay(d);
    report(result);
    return 0;
}

int main(int argc,char **argv) {
    /* The Scribe GTK build crashes on an explicitly empty DISPLAY. */
    const char *xdisplay=getenv("DISPLAY");
    if (!xdisplay || !*xdisplay) return 2;
    if (!gtk_init_check(&argc,&argv)) return 2;
    if (argc>1 && !strcmp(argv[1],"panel-type")) return panel_type();
    if (argc>1 && !strcmp(argv[1],"source-type")) {
        Hint *h=g_malloc0(sizeof *h);
        read_source(h);
        report(kinds[h->kind]);
        g_free(h);
        return 0;
    }
    managed=argc>1 && !strcmp(argv[1],"--managed");
    int check=managed && argc==3 && !strcmp(argv[2],"--check");
    if (managed && argc!=2 && !check) return 2;
    window=gtk_window_new(0);
    gtk_window_set_decorated(window,0);
    gtk_window_set_resizable(window,0);
    if (argc>1 && !managed) {
        if (!strcmp(argv[1],"off")) notice.label="Mercury 悬浮已关闭";
        gtk_window_set_title(window,"L:D_N:overlay_A:KSShareNotice_ID:io.peerconnection.share");
        gtk_window_set_accept_focus(window,0);
        gtk_window_set_position(window,1);
        gtk_container_add(window,canvas(&notice));
        gtk_widget_show_all(window);
        g_timeout_add(1200,quit,0);
    } else {
        gtk_window_set_title(window,"L:D_N:overlay_M:dismissible_A:KSSharePeer_ID:io.peerconnection.share");
        gtk_window_set_accept_focus(window,1);
        gtk_window_set_modal(window,1);
        void *box=gtk_hbox_new(0,8);
        add_button(box,&send);
        add_button(box,&close_button);
        gtk_container_add(window,box);
        connect_signal(window,"delete-event",on_delete,0);
        if (!watch_start()) return 3;
        /* A single startup acknowledgement. No document or process data. */
        if (managed) {
            if (write(1,"1",1)!=1) return 4;
            /* Do not pass the service's readiness pipe to the KPM launcher. */
            if (dup2(2,1)<0) return 4;
            /* Verify the actual subscription without entering GTK's event
             * loop, displaying a control or resolving a document. */
            if (check) { XCloseDisplay(display); return 0; }
        } else report("ready");
    }
    gtk_main();
    if (display) XCloseDisplay(display);
    return 0;
}
