# Draws the owner's PC from its parts list, for crates/cs-app/assets/night-*.jpg. Own shapes, no logos. 1 unit is 207 mm.
# pip install bpy, then:
#   python pc.py -- w=2160 h=1560 spp=28 exp=0.5 lexp=0.2 az=35 cz=1.05 tz=1.2 dist=9.0 lens=62 passes=base,case,rad,pump,ram,gpu,board out=night
# "base" is the PC with its lights off. Every other pass is one group of lights in white, saved as a grey JPEG.
# The room of Devices (assets/room-*.jpg) has every thing alone in it. For each of none, globe, stem, router, fryer, box, mouse, pc:
#   python pc.py -- w=2160 h=1560 spp=26 exp=0.5 lexp=0.2 az=0 cz=1.75 tz=1.15 dist=16.6 lens=62 sy=-0.015 only=globe passes=base,glow out=globe
# The PC has the six passes above, "none" is the empty room, and "mouse" has only its base: it has no lights. THING and CUT lines are the numbers for src/room.rs.
# ANCHOR lines give places in the picture, at 1440 by 1040, for the lines on Home.
import bpy, math, sys, bmesh, os
from mathutils import Vector
args=sys.argv[sys.argv.index('--')+1:]
opt=dict(a.split('=') for a in args)
theme=opt.get('theme','night'); W=int(opt.get('w',720)); H=int(opt.get('h',520)); SPP=int(opt.get('spp',48)); passes=opt.get('passes','base').split(','); out=opt.get('out','out')
bpy.ops.wm.read_factory_settings(use_empty=True)
S=bpy.context.scene; C=bpy.context.collection
light=theme=='day'
white=opt.get('col')=='white'; case=opt.get('case','glass'); cool=opt.get('cooler','aio')
def mat(n,col,rough=.5,metal=0,emit=None,trans=0,coat=0):
    m=bpy.data.materials.new(n); m.use_nodes=True
    nt=m.node_tree; b=next((x for x in nt.nodes if x.type=='BSDF_PRINCIPLED'),None)
    b.inputs['Base Color'].default_value=(*col,1); b.inputs['Roughness'].default_value=rough; b.inputs['Metallic'].default_value=metal
    if trans: b.inputs['Transmission Weight'].default_value=trans
    if coat: b.inputs['Coat Weight'].default_value=coat
    if emit is not None:
        b.inputs['Emission Color'].default_value=(1,1,1,1); b.inputs['Emission Strength'].default_value=emit
    return m
k=1
shell=mat('shell',(.62,.63,.64) if white else (.035,.035,.042),.42,.2 if white else .6)
inner=mat('inner',(.42,.43,.45) if white else (.06,.06,.068),.5,.1)
board=mat('board',(.045,.046,.05),.45,.1)
metal=mat('metal',(.32,.33,.35) if light else (.22,.22,.24),.32,.85)
dark=mat('dark',(.03,.03,.034),.4,.1)
frost=mat('frost',(.8,.8,.82),.35,0,trans=.55)
rubber=mat('rubber',(.01,.01,.011),.6)
fanframe=mat('fanframe',(.62,.63,.65) if white else (.02,.02,.023),.45)
floorm=mat('floor',(.80,.81,.82) if light else (.07,.07,.085),.5 if light else .62,0)
gloss=mat('gloss',(.05,.05,.06),.24,0)
GROUPS=('case','rad','pump','ram','gpu','board','glow')
LED={g:mat('led_'+g,(.22,.22,.24),.35,0,emit=0) for g in GROUPS}
def finish(o,m,bev=0,smooth=True,parent=None):
    o.data.materials.append(m)
    if bev:
        x=o.modifiers.new('b','BEVEL'); x.width=bev; x.segments=3; x.limit_method='ANGLE'
    if smooth:
        for p in o.data.polygons: p.use_smooth=True
        if bev:
            w=o.modifiers.new('w','WEIGHTED_NORMAL')
    if parent: o.parent=parent
    return o
def box(c,s,m,bev=.012,parent=None):
    me=bpy.data.meshes.new('box'); bm=bmesh.new(); bmesh.ops.create_cube(bm,size=1); 
    for v in bm.verts: v.co=Vector((v.co.x*s[0],v.co.y*s[1],v.co.z*s[2]))
    bm.to_mesh(me); bm.free(); o=bpy.data.objects.new('box',me); C.objects.link(o); o.location=c
    return finish(o,m,bev,parent=parent)
def cyl(c,r,d,m,axis='Z',seg=64,bev=.006,parent=None):
    me=bpy.data.meshes.new('cyl'); bm=bmesh.new(); bmesh.ops.create_cone(bm,cap_ends=True,segments=seg,radius1=r,radius2=r,depth=d); bm.to_mesh(me); bm.free()
    o=bpy.data.objects.new('cyl',me); C.objects.link(o); o.location=c
    if axis=='X': o.rotation_euler=(0,math.pi/2,0)
    if axis=='Y': o.rotation_euler=(math.pi/2,0,0)
    return finish(o,m,bev,parent=parent)
def torus(c,R,r,m,parent=None,seg=96):
    me=bpy.data.meshes.new('t'); vs=[];fs=[];n=12
    for i in range(seg):
        a=2*math.pi*i/seg
        for j in range(n):
            b=2*math.pi*j/n; vs.append(((R+r*math.cos(b))*math.cos(a),(R+r*math.cos(b))*math.sin(a),r*math.sin(b)))
    for i in range(seg):
        for j in range(n): fs.append((i*n+j,((i+1)%seg)*n+j,((i+1)%seg)*n+(j+1)%n,i*n+(j+1)%n))
    me.from_pydata(vs,[],fs); o=bpy.data.objects.new('t',me); C.objects.link(o); o.location=c
    return finish(o,m,parent=parent)
F=.575
def ringframe(m,parent,s=F,d=.115):
    # square plate with a round hole, built as a grid between circle and rounded square
    seg=96; me=bpy.data.meshes.new('fr'); vs=[];fs=[]; r=s*.462; h=s/2; cr=.05
    def sq(a):
        x,y=math.cos(a),math.sin(a); p=14
        t=(abs(x)**p+abs(y)**p)**(-1/p); return x*h*t,y*h*t
    for i in range(seg):
        a=2*math.pi*i/seg; X,Y=sq(a)
        vs+= [(r*math.cos(a),r*math.sin(a),-d/2),(X,Y,-d/2),(X,Y,d/2),(r*math.cos(a),r*math.sin(a),d/2)]
    for i in range(seg):
        j=(i+1)%seg
        for q in range(4):
            fs.append((i*4+q,j*4+q,j*4+(q+1)%4,i*4+(q+1)%4))
    me.from_pydata(vs,[],fs); o=bpy.data.objects.new('fr',me); C.objects.link(o)
    bm=bmesh.new(); bm.from_mesh(me); bmesh.ops.recalc_face_normals(bm,faces=bm.faces); bm.to_mesh(me); bm.free()
    return finish(o,m,.006,parent=parent)
def tube(pts,r,m):
    cu=bpy.data.curves.new('tube','CURVE'); cu.dimensions='3D'; cu.bevel_depth=r; cu.bevel_resolution=6; cu.resolution_u=24
    sp=cu.splines.new('BEZIER'); sp.bezier_points.add(len(pts)-1)
    for p,q in zip(sp.bezier_points,pts): p.co=q; p.handle_left_type=p.handle_right_type='AUTO'
    o=bpy.data.objects.new('tube',cu); C.objects.link(o); cu.materials.append(m); return o

def nodes(m): return m.node_tree.nodes, m.node_tree.links, next(x for x in m.node_tree.nodes if x.type=='BSDF_PRINCIPLED')
# Frosted blades that glow, brighter near the hub where the LEDs sit.
GLOW={}
for g in ('case','rad','gpu'):
    m=mat('glow_'+g,(.20,.20,.22),.4,0,emit=0,trans=.35); N,L,b=nodes(m); GLOW[g]=m
    co=N.new('ShaderNodeTexCoord'); ln=N.new('ShaderNodeVectorMath'); ln.operation='LENGTH'; L.new(co.outputs['Object'],ln.inputs[0])
    mr=N.new('ShaderNodeMapRange'); mr.inputs['From Min'].default_value=F*.15; mr.inputs['From Max'].default_value=F*.45; mr.inputs['To Min'].default_value=1; mr.inputs['To Max'].default_value=.30
    L.new(ln.outputs['Value'],mr.inputs['Value'])
    # The camera sees the blades dimmer than the room does, or they'd be one flat patch of colour.
    lp=N.new('ShaderNodeLightPath'); dim=N.new('ShaderNodeMapRange'); dim.inputs['To Min'].default_value=1; dim.inputs['To Max'].default_value=.2; L.new(lp.outputs['Is Camera Ray'],dim.inputs['Value'])
    mu=N.new('ShaderNodeMath'); mu.operation='MULTIPLY'; L.new(mr.outputs['Result'],mu.inputs[0]); L.new(dim.outputs['Result'],mu.inputs[1]); L.new(mu.outputs[0],b.inputs['Emission Color'])
def fan(loc,rot,grp,spin=0,nb=9,sc=1,frame=True):
    e=bpy.data.objects.new('fan',None); C.objects.link(e); e.location=loc; e.rotation_euler=rot; e.scale=(sc,sc,sc)
    if frame: ringframe(fanframe,e)
    cyl((0,0,0),F*.172,.10,fanframe,parent=e,bev=.008)
    for z in (.051,-.051): torus((0,0,z),F*.135,.003,LED[grp],e)
    for b in range(nb):
        a0=2*math.pi*b/nb+spin; vs=[];fs=[]; nr,nc=12,9
        for i in range(nr):
            u=i/(nr-1); R=F*(.165+.285*u)
            for j in range(nc):
                v=j/(nc-1); ang=a0+(v-.5)*(.60-.02*u)*9/nb+.80*u**1.25; z=(.5-v)*(.085-.03*u)+.012*math.sin(v*math.pi)
                vs.append((R*math.cos(ang),R*math.sin(ang),z))
        for i in range(nr-1):
            for j in range(nc-1): fs.append((i*nc+j,(i+1)*nc+j,(i+1)*nc+j+1,i*nc+j+1))
        me=bpy.data.meshes.new('bl'); me.from_pydata(vs,[],fs); o=bpy.data.objects.new('bl',me); C.objects.link(o)
        x=o.modifiers.new('s','SOLIDIFY'); x.thickness=.006
        finish(o,GLOW[grp],parent=e)
    return e
def prism(pts,y,d,m,bev=.006):
    """A flat shape in x and z, pulled towards the back by d."""
    n=len(pts); vs=[(x,y,z) for x,z in pts]+[(x,y+d,z) for x,z in pts]
    fs=[tuple(range(n)),tuple(range(2*n-1,n-1,-1))]+[(i,i+n,(i+1)%n+n,(i+1)%n) for i in range(n)]
    me=bpy.data.meshes.new('pr'); me.from_pydata(vs,[],fs); bm=bmesh.new(); bm.from_mesh(me); bmesh.ops.recalc_face_normals(bm,faces=bm.faces); bm.to_mesh(me); bm.free()
    o=bpy.data.objects.new('pr',me); C.objects.link(o); return finish(o,m,bev,smooth=False)
steel=mat('steel',(.030,.031,.036),.46,.35)
gold=mat('gold',(.42,.29,.13),.34,.9)
wood=mat('wood',(.20,.095,.045),.55); N,L,b=nodes(wood)
co=N.new('ShaderNodeTexCoord'); mp=N.new('ShaderNodeMapping'); mp.inputs['Scale'].default_value=(30,30,1.6); no=N.new('ShaderNodeTexNoise'); no.inputs['Scale'].default_value=2.2; no.inputs['Detail'].default_value=6
cr=N.new('ShaderNodeValToRGB'); cr.color_ramp.elements[0].color=(.085,.038,.018,1); cr.color_ramp.elements[1].color=(.22,.105,.048,1); cr.color_ramp.elements[0].position=.35; cr.color_ramp.elements[1].position=.68
L.new(co.outputs['Object'],mp.inputs[0]); L.new(mp.outputs[0],no.inputs['Vector']); L.new(no.outputs[0],cr.inputs[0]); L.new(cr.outputs[0],b.inputs['Base Color'])
# Perforated steel: staggered round holes, worked out in the material. The stored coordinates count holes.
mesh=mat('mesh',(.026,.027,.031),.5,.3); N,L,b=nodes(mesh)
uv=N.new('ShaderNodeUVMap'); uv.uv_map='UVMap'; tr=N.new('ShaderNodeBsdfTransparent'); mx=N.new('ShaderNodeMixShader'); ou=next(x for x in N if x.type=='OUTPUT_MATERIAL')
def vm(op,a,v): x=N.new('ShaderNodeVectorMath'); x.operation=op; L.new(a,x.inputs[0]); x.inputs[1].default_value=v; return x.outputs['Value' if op=='LENGTH' else 'Vector']
near=[]
for off in (0,.5):
    c=vm('ADD',uv.outputs[0],(off,off,0)); c=vm('FRACTION',c,(0,0,0)); c=vm('SUBTRACT',c,(.5,.5,0)); c=vm('MULTIPLY',c,(1,1,0)); near.append(vm('LENGTH',c,(0,0,0)))
mi=N.new('ShaderNodeMath'); mi.operation='MINIMUM'; L.new(near[0],mi.inputs[0]); L.new(near[1],mi.inputs[1])
gt=N.new('ShaderNodeMath'); gt.operation='GREATER_THAN'; L.new(mi.outputs[0],gt.inputs[0]); gt.inputs[1].default_value=.285
L.new(gt.outputs[0],mx.inputs['Factor' if 'Factor' in mx.inputs else 'Fac']); L.new(tr.outputs[0],mx.inputs[1]); L.new(b.outputs[0],mx.inputs[2]); L.new(mx.outputs[0],ou.inputs['Surface'])

# ---- the case: AeroCool D501A, black. x goes to the front, the glass faces -y, z is up
X0,X1=-1.105,1.105; Y0,Y1=-.515,.515; Z0,Z1=.075,2.375; XF=.89; t=.022
box(((X0+XF)/2,0,Z1-t/2),(XF-X0,Y1-Y0,t),steel,.01); box(((X0+XF)/2,0,Z0+t/2),(XF-X0,Y1-Y0,t),steel,.01)
box(((X0+XF)/2,Y1-t/2,(Z0+Z1)/2),(XF-X0-.02,t,Z1-Z0-.02),inner,.006)
box((X0+t/2,0,(Z0+Z1)/2),(t,Y1-Y0-.01,Z1-Z0-.01),steel,.008)
# The frame around the glass: a wide post at the front, rails, and steel over the power supply.
box((X0+.035,Y0+.010,(Z0+Z1)/2),(.07,.026,Z1-Z0),steel,.006); box((XF-.075,Y0+.010,(Z0+Z1)/2),(.15,.026,Z1-Z0),steel,.006)
box(((X0+XF)/2,Y0+.012,Z1-.045),(XF-X0,.024,.09),steel,.008); box(((X0+XF)/2,Y0+.016,.30),(XF-X0,.024,.44),steel,.008)
box((X0+.40,Y0+.004,.30),(.56,.004,.32),steel,.002)
box((-.22,.0,.525),(1.74,1.0,.022),inner,.006)
for x,s_ in ((-.96,1),(.80,-1)):
    for y in (-.40,.40):
        o=box((x,y,.04),(.24,.15,.085),rubber,.02); o.rotation_euler=(0,math.radians(9*s_),0)
# The front: mesh with round edges, a solid rim at the top and bottom, and the wood strip at the far side.
def frontwall(x1,r,z0,z1,m,pitch=.019,y1=Y1-.095):
    pts=[(XF,Y0)]+[(x1-r+r*math.sin(a),Y0+r-r*math.cos(a)) for a in [math.pi/2*i/12 for i in range(13)]]+[(x1,y1)]
    me=bpy.data.meshes.new('fw'); vs=[];fs=[];uvs=[];u=[0]
    for p,q in zip(pts,pts[1:]): u.append(u[-1]+math.dist(p,q))
    for p in pts: vs+=[(p[0],p[1],z0),(p[0],p[1],z1)]
    for i in range(len(pts)-1): fs.append((2*i,2*i+2,2*i+3,2*i+1)); uvs+=[(u[i]/pitch,z0/pitch),(u[i+1]/pitch,z0/pitch),(u[i+1]/pitch,z1/pitch),(u[i]/pitch,z1/pitch)]
    me.from_pydata(vs,[],fs); l=me.uv_layers.new(name='UVMap')
    for i,c in enumerate(uvs): l.data[i].uv=c
    o=bpy.data.objects.new('fw',me); C.objects.link(o); return finish(o,m)
frontwall(X1,.10,Z0+.05,Z1-.05,mesh)
for a,b_ in ((Z0,Z0+.055),(Z1-.055,Z1)): frontwall(X1+.002,.10,a,b_,steel)
pts=[(XF,Y0)]+[(X1-.10+.10*math.sin(a),Y0+.10-.10*math.cos(a)) for a in [math.pi/2*i/12 for i in range(13)]]+[(X1,Y1-.095),(XF,Y1-.095)]
for z in (Z0+.004,Z1-.004):
    me=bpy.data.meshes.new('cap'); me.from_pydata([(x,y,z) for x,y in pts],[],[tuple(range(len(pts)))]); o=bpy.data.objects.new('cap',me); C.objects.link(o); finish(o,steel,smooth=False)
box(((XF+X1)/2+.006,Y1-.046,(Z0+Z1)/2),(X1-XF+.02,.092,Z1-Z0),wood,.008)
box(((XF+X1)/2-.03,Y1-.098,(Z0+Z1)/2),(X1-XF,.008,Z1-Z0-.03),dark,.001)
# Behind the mesh is a steel plate, so only the three round openings show the fans.
def plate(z,h,x=1.064):
    vs=[];fs=[];seg=96;w0,w1=Y0+.045,Y1-.098
    for i in range(seg):
        a=2*math.pi*i/seg; c,s_=math.cos(a),math.sin(a); r=F*.466; cy_=-.01
        k_=min(((w1 if c>0 else w0)-cy_)/c if abs(c)>1e-6 else 9,(h/2 if s_>0 else -h/2)/s_ if abs(s_)>1e-6 else 9)
        vs+=[(x,cy_+r*c,z+r*s_),(x,cy_+k_*c,z+k_*s_)]
    for i in range(seg): j=(i+1)%seg; fs.append((2*i,2*i+1,2*j+1,2*j))
    me=bpy.data.meshes.new('pl'); me.from_pydata(vs,[],fs); o=bpy.data.objects.new('pl',me); C.objects.link(o); finish(o,dark,smooth=False)
    for y,z_ in ((w0,z-h/2),(w0,z+h/2),(w1,z-h/2),(w1,z+h/2)): box((x-.002,y+(.02 if y<0 else -.02),z_),(.004,.05,.05),dark,0)
for i in range(3): plate(.632+i*.594,.594)
box((1.062,(Y0+Y1)/2-.027,.215),(.004,.91,.25),dark,0); box((1.062,(Y0+Y1)/2-.027,2.24),(.004,.91,.25),dark,0)
box((.975,Y0+.04,(Z0+Z1)/2),(.185,.006,Z1-Z0-.03),dark,0)
box((XF-.02,Y0+.032,(Z0+Z1)/2),(.03,.022,Z1-Z0-.03),dark,0)
# ---- the board: IO cover, heatsinks, M.2 plates
yb=Y1-.05
box((-.46,yb,1.27),(1.18,.02,1.47),board,.004)
prism([(-1.05,1.34),(-.80,1.34),(-.74,1.46),(-.74,1.99),(-.84,2.0),(-1.05,2.0)],yb-.24,.23,steel,.012)
for q in range(3): prism([(-1.03,1.44+q*.035),(-.78,1.52+q*.035),(-.78,1.53+q*.035),(-1.03,1.45+q*.035)],yb-.245,.01,metal,.001)
# The lit sign on it: three slanted strokes, our own shape and nobody's logo.
for q,(a,h) in enumerate(((0,.15),(.058,.19),(.116,.15))): prism([(-1.0+a,1.67),(-.965+a,1.67),(-.925+a,1.67+h),(-.96+a,1.67+h)],yb-.252,.014,LED['board'],.004)
box((-.45,yb-.09,1.945),(.50,.16,.10),steel,.02); 
for q in range(5): box((-.66+q*.1,yb-.172,1.945),(.012,.008,.09),dark,.001)
prism([(-1.04,.56),(.10,.56),(.10,1.12),(-1.04,1.12)],yb-.05,.045,steel,.01)
for q in range(4): prism([(-.30+q*.05,1.10),(-.285+q*.05,1.10),(.035+q*.05-.05,.60),(.02+q*.05-.05,.60)],yb-.056,.01,metal,.001)
box((.10,yb-.04,1.58),(.045,.07,.34),dark,.006)
for q in range(9): tube([(.12,yb-.06,1.44+q*.034),(.20,yb-.16,1.44+q*.034),(.30,yb-.10,1.42+q*.036),(.36,yb+.02,1.40+q*.036)],.011,rubber)
# ---- the pump: Arctic Liquid Freezer III Pro. A round cap with a ring of lit fins
px,pz=-.50,1.60; yp=yb-.02
box((px,yp-.05,pz),(.42,.09,.42),dark,.04); cyl((px,yp-.17,pz),.205,.17,steel,'Y',bev=.014,seg=96); cyl((px,yp-.262,pz),.196,.02,dark,'Y',bev=.004,seg=96)
e=bpy.data.objects.new('p',None); C.objects.link(e); e.location=(px,yp-.274,pz); e.rotation_euler=(math.pi/2,0,0)
for q in range(44):
    a=2*math.pi*q/44; o=box((.144*math.cos(a),.144*math.sin(a),0),(.074,.0105,.006),LED['pump'],.002,e); o.rotation_euler=(0,0,a)
torus((0,0,-.002),.196,.005,steel,e); cyl((px,yp-.276,pz),.100,.014,gloss,'Y',bev=.004,seg=96)
# ---- the memory: two Corsair Vengeance RGB sticks
for x in (-.150,-.068):
    box((x,yb-.11,1.60),(.036,.17,.645),steel,.004); prism([(x-.016,1.285),(x+.016,1.285),(x+.016,1.915),(x-.016,1.915)],yb-.232,.040,LED['ram'],.006)
    for z in (1.282,1.918): box((x,yb-.213,z),(.038,.05,.012),dark,.003)
# ---- the card: ASRock Taichi. Backplate up, three lit fans down, a lit sign on the side
gx0,gx1=-1.03,.55; gm=(gx0+gx1)/2; gy=yb-.36
box((gm,gy,1.195),(gx1-gx0,.66,.014),steel,.005); box((gm+.02,gy,1.075),(gx1-gx0-.05,.64,.20),dark,.02)
side=gy-.335
prism([(gx0,.95),(gx1-.10,.95),(gx1,1.03),(gx1,1.185),(gx0+.05,1.185),(gx0,1.14)],side,.05,steel,.012)
for a,b_ in ((gx0+.04,gx0+.40),(gx1-.42,gx1-.06)): prism([(a,1.158),(b_,1.158),(b_-.02,1.168),(a+.02,1.168)],side-.004,.01,gold,.002)
prism([(gx0+.02,.965),(gx0+.62,.965),(gx0+.66,.985),(gx0+.02,.985)],side-.004,.01,gold,.002)
prism([(gx1-.45,.965),(gx1-.12,.965),(gx1-.09,.985),(gx1-.49,.985)],side-.004,.01,gold,.002)
# Where the card has its name: plain bars, no letters.
for a,w_ in ((-.33,.05),(-.255,.51),(.28,.05)): prism([(gm+a,1.058),(gm+a+w_,1.058),(gm+a+w_+.012,1.094),(gm+a+.012,1.094)],side-.006,.014,LED['gpu'],.004)
for i,c in enumerate((gm-.50,gm,gm+.50)): fan((c,gy,.965),(0,0,0),'gpu',i*.3,11,.82,False)
for dx in (-.265,.265): box((gm+dx,gy,.93),(.014,.50,.014),LED['gpu'],.003)
box((X0+.03,gy+.1,1.05),(.012,.5,.32),metal,.003)
# ---- the radiator under the roof with three P12 fans
box((-.10,.02,2.275),(1.92,.60,.15),dark,.012)
for i in range(3): fan((-.70+i*.585,.02,2.13),(0,0,0),'rad',i*.3,9)
tube([(px+.13,yp-.20,pz+.13),(px+.32,yp-.38,1.80),(.28,yp-.46,1.86),(.66,.10,2.06),(.76,.12,2.22)],.034,rubber)
tube([(px+.05,yp-.20,pz+.18),(px+.26,yp-.33,1.90),(.26,yp-.38,1.95),(.58,.20,2.10),(.68,.22,2.24)],.034,rubber)
# Slot covers under the card.
for q in range(4): box((X0+.028,.16,.60+q*.095),(.008,.40,.07),metal,.004)
# ---- the case fans
for i in range(3): fan((.995,-.01,.632+i*.594),(0,math.pi/2,0),'case',i*.25,9)
fan((X0+.085,-.10,1.735),(0,math.pi/2,0),'case',.2,9)
# ---- the room for Devices: one thing alone in it, so the app can put any things beside each other
only=opt.get('only')
if only:
    if only=='pc':
        turn=bpy.data.objects.new('turn',None); C.objects.link(turn)
        for o in C.objects:
            if o.parent is None and o is not turn: o.parent=turn
        turn.rotation_euler=(0,0,math.radians(-22)); turn.scale=(.94,.94,.94)
    else:
        for o in list(C.objects): bpy.data.objects.remove(o)
    def sphere(c,r,m):
        me=bpy.data.meshes.new('s'); bm=bmesh.new(); bmesh.ops.create_uvsphere(bm,u_segments=96,v_segments=64,radius=r); bm.to_mesh(me); bm.free(); o=bpy.data.objects.new('s',me); C.objects.link(o); o.location=c; return finish(o,m)
    glow=LED['glow']; N,L,b=nodes(glow); b.inputs['Base Color'].default_value=(.14,.14,.15,1)
    # A frosted globe: a little darker towards its edge, and the camera sees it dimmer than the room does.
    if only in ('globe','stem'):
        lw=N.new('ShaderNodeLayerWeight'); lw.inputs['Blend'].default_value=.35; mr=N.new('ShaderNodeMapRange'); mr.inputs['To Min'].default_value=1; mr.inputs['To Max'].default_value=.12; L.new(lw.outputs['Facing'],mr.inputs['Value'])
        lp=N.new('ShaderNodeLightPath'); dim=N.new('ShaderNodeMapRange'); dim.inputs['To Min'].default_value=1; dim.inputs['To Max'].default_value=float(opt.get('see','.42')); ad=N.new('ShaderNodeMath'); ad.operation='MAXIMUM'; L.new(lp.outputs['Is Camera Ray'],ad.inputs[0]); L.new(lp.outputs['Is Glossy Ray'],ad.inputs[1]); L.new(ad.outputs[0],dim.inputs['Value'])
        mu=N.new('ShaderNodeMath'); mu.operation='MULTIPLY'; L.new(mr.outputs['Result'],mu.inputs[0]); L.new(dim.outputs['Result'],mu.inputs[1]); L.new(mu.outputs[0],b.inputs['Emission Color'])
    body=mat('body',(.045,.046,.053),.38,.25); part=mat('part',(.085,.086,.095),.42,.1)
    if only=='globe': cyl((0,-.2,.05),.33,.10,dark,bev=.02); sphere((0,-.2,.64),.56,glow)
    if only=='stem': cyl((0,0,.03),.36,.06,dark,bev=.02); cyl((0,0,.75),.022,1.45,metal,bev=0); sphere((0,0,1.70),.35,glow)
    if only=='router': box((0,-.1,.62),(.50,.34,1.18),body,.11); box((0,-.275,.30),(.16,.01,.018),glow,.004); box((0,-.1,.02),(.62,.44,.04),dark,.015)
    if only=='fryer':
        box((0,0,.80),(1.22,1.15,1.44),body,.24); box((0,-.10,.52),(1.06,1.02,.80),part,.16); box((0,-.70,.62),(.26,.24,.11),metal,.05)
        cyl((0,-.565,1.19),.17,.06,metal,'Y',bev=.015); torus((0,0,0),.20,.007,glow).location=(0,-.585,1.19); C.objects[-1].rotation_euler=(math.pi/2,0,0); cyl((0,0,.04),.46,.08,rubber,bev=.01)
    # Anything we have no shape for: a plain rounded box with a small light.
    if only=='box': box((0,-.1,.42),(.78,.62,.78),body,.16); torus((0,0,0),.10,.006,glow).location=(0,-.415,.46); C.objects[-1].rotation_euler=(math.pi/2,0,0); box((0,-.1,.02),(.60,.46,.04),dark,.015)
    # A wireless mouse without lights, on a small stand so that its back can be seen. Bigger than life beside the PC.
    if only=='mouse':
        stand=bpy.data.objects.new('stand',None); C.objects.link(stand); stand.location=(0,-.1,.82); stand.rotation_euler=(math.radians(52),0,0); stand.scale=(1.32,)*3
        turn=bpy.data.objects.new('turn',None); C.objects.link(turn); turn.parent=stand; turn.rotation_euler=(0,0,math.radians(-24))
        def width(t): return .335*(1-.10*math.exp(-((t-.12)/.38)**2))*(1-abs(t)**5)**.5*(1+.05*(-t))
        def height(t): return .44*(1-abs((t+.22)/1.30)**2.6)**.62*(1-abs(t)**7)**.42
        def hull(m,grow=0,lo=0):
            n,k_=72,48; vs=[]; fs=[]
            for i in range(n+1):
                t=-math.cos(math.pi*i/n)*.9995; w,h=width(t)+grow,height(t)+grow
                for j in range(k_+1):
                    a=math.pi*j/k_; c_,s_=math.cos(a),math.sin(a)
                    vs.append((math.copysign(abs(c_)**.62,c_)*w,t*.66,max(lo,s_**.80*h)))
            for i in range(n):
                for j in range(k_): q=i*(k_+1)+j; fs.append((q,q+k_+1,q+k_+2,q+1))
                fs.append((i*(k_+1),i*(k_+1)+k_,(i+1)*(k_+1)+k_,(i+1)*(k_+1)))
            me=bpy.data.meshes.new('hull'); me.from_pydata(vs,[],fs); me.validate(); o=bpy.data.objects.new('hull',me); C.objects.link(o); return finish(o,m,parent=turn)
        skin=mat('skin',(.042,.042,.050),.34,.0,coat=.35); hull(skin)
        slot=mat('slot',(.004,.004,.005),.7)
        # The gaps between the keys lie just above the skin, and follow it.
        def gap(pts,r=.0055):
            tube(pts,r,slot).parent=turn
        def on(x,t): 
            w,h=width(t),height(t); c_=min(1,abs(x)/w)**(1/.62); return (x,t*.66,(1-c_*c_)**.40*h+.0005)
        gap([on(0,t/40) for t in range(3,39)])
        gap([on(x/40*width(.02)*.93,.02+.05*(1-(x/40)**2)) for x in range(-38,39,2)])
        cyl((0,.40,height(.60)-.035),.085,.075,rubber,'X',bev=.012,parent=turn)
        for t0,t1 in ((-.20,.10),(.14,.44)):
            pts=[(-width(t)*.985+.012,t*.66,.215) for t in [t0+(t1-t0)*i/8 for i in range(9)]]; tube(pts,.024,mat('side',(.02,.02,.023),.4)).parent=turn
        # stand: a slanted foot under the mouse
        cyl((0,.05,.40),.05,.78,metal,bev=0); cyl((0,-.05,.025),.42,.05,dark,bev=.015)
things=[o for o in C.objects if o.type in ('MESH','CURVE')]
# room
bpy.ops.mesh.primitive_plane_add(size=1); 
def cyc():
    vs=[];fs=[];prof=[(-14,0)]+[(3.2+1.6*math.sin(a),1.6-1.6*math.cos(a)) for a in [i*math.pi/2/14 for i in range(15)]]+[(4.8,16)]
    for x in (-18,18): vs+= [(x,y,z) for y,z in prof]
    n=len(prof)
    for i in range(n-1): fs.append((i,i+1,n+i+1,n+i))
    me=bpy.data.meshes.new('cyc'); me.from_pydata(vs,[],fs); o=bpy.data.objects.new('cyc',me); C.objects.link(o); finish(o,floorm)
bpy.data.objects.remove(bpy.context.object); cyc()
if not light:
    fl=box((0,-5.4,.0005),(36,17.2,.001),gloss,0)
# lights
base=[]
def area(loc,tgt,size,energy,col=(1,1,1),sy=None,gl=True):
    l=bpy.data.lights.new('a','AREA'); l.energy=energy; l.size=size; l.color=col
    if sy: l.shape='RECTANGLE'; l.size_y=sy
    o=bpy.data.objects.new('a',l); C.objects.link(o); o.location=loc; o.rotation_euler=(Vector(tgt)-Vector(loc)).to_track_quat('-Z','Y').to_euler(); base.append(o); o.visible_glossy=gl; return o
wld=bpy.data.worlds.new('w'); S.world=wld; wld.use_nodes=True; bg=next(n for n in wld.node_tree.nodes if n.type=='BACKGROUND')
if light:
    area((-3,-5,6),(0,0,1),5,520); area((6,-3,4),(0,0,1.2),3,160); area((0,0,7),(0,0,0),6,180); W_E=(.93,.95,1,1),.75
elif only:
    # The same light everywhere along the floor, so a thing looks right wherever it stands.
    def sun(d,e_,col,ang):
        l=bpy.data.lights.new('s','SUN'); l.energy=e_; l.color=col; l.angle=math.radians(ang); o=bpy.data.objects.new('s',l); C.objects.link(o); o.rotation_euler=(-Vector(d)).to_track_quat('-Z','Y').to_euler(); base.append(o); o.visible_glossy=False
    sun((-4.5,-1.0,3.4),.42,(.66,.74,1),50); sun((4.2,-3.4,4.4),.36,(.95,.95,1),50); sun((-1.5,-5.5,2.2),.30,(.85,.9,1),60)
    if only=='pc':
        # More light into the case, but none of it on the room, or the PC would stand in a bright patch.
        sun((-1.5,-5.5,2.2),.80,(.85,.9,1),60); cl=bpy.data.collections.new('lit'); [cl.objects.link(o) for o in things]; base[-1].light_linking.receiver_collection=cl
    if only=='mouse':
        # Without lights of its own it would only be a shape. Again none of it falls on the room.
        cl=bpy.data.collections.new('lit'); [cl.objects.link(o) for o in things]
        for d,e_ in (((-3.5,2.6,3.2),11),((3.6,2.6,1.6),9),((-1.2,-4.5,4.5),1.9)): sun(d,e_,(.85,.9,1),30); base[-1].light_linking.receiver_collection=cl
    area((0,1.2,5.2),(0,.9,0),40,900,(.8,.86,1),sy=1.6,gl=False); W_E=(.5,.6,1,1),.035
else:
    area((-4.5,1.0,4.6),(0,0,1.6),2.2,150,(.66,.74,1),gl=False); area((4.2,-3.4,4.4),(.3,0,1.2),2.4,150,(.9,.92,1),gl=False); area((-2.5,-5.5,3.6),(0,0,1.1),3,110,(.85,.9,1),gl=False); area((0,.4,5.5),(0,0,2),2.6,90,(.8,.86,1),gl=opt.get('scene')!='room'); W_E=(.5,.6,1,1),.035
# camera
cam=bpy.data.cameras.new('c'); co=bpy.data.objects.new('c',cam); C.objects.link(co); S.camera=co
az=math.radians(float(opt.get('az',38))); dist=float(opt.get('dist',8.2)); cz=float(opt.get('cz',1.75)); tz=float(opt.get('tz',1.12)); tx=float(opt.get('tx',0))
tgt=Vector((tx,0,tz)); co.location=(math.sin(az)*dist,-math.cos(az)*dist,cz); co.rotation_euler=(tgt-co.location).to_track_quat('-Z','Y').to_euler()
cam.lens=float(opt.get('lens',62)); cam.sensor_width=36; cam.shift_x=float(opt.get('sx',0)); cam.shift_y=float(opt.get('sy',0))
S.render.engine='CYCLES'; cy=S.cycles; cy.samples=SPP; cy.use_denoising=True; cy.max_bounces=8; cy.use_adaptive_sampling=True; cy.adaptive_threshold=.02
S.render.resolution_x=W; S.render.resolution_y=H; S.render.image_settings.file_format='PNG'
S.view_settings.view_transform='AgX' if not light else 'AgX'
try: S.view_settings.look='AgX - Medium High Contrast'
except Exception as ex: print(ex)
from bpy_extras.object_utils import world_to_camera_view as w2c
co=S.camera
bpy.context.view_layer.update()
for n,p in dict(rad=(-.70,-.27,2.07),rear=(X0+.15,-.37,1.60),pump=(px-.15,yp-.28,pz-.12),top=(0,0,2.375),gpu=(gm,side,1.07),f0=(X1,0,1.9),left=(X0,Y0,1.2),right=(X1,Y1,1.2)).items():
    v=w2c(S,co,Vector(p)); print('ANCHOR',n,round(v.x*1440),round((1-v.y)*1040))
if only:
    # Cut out what belongs to this thing: its own place for the picture, much more for its light on the floor.
    xs=[];ys=[]
    for o in things:
        for c_ in o.bound_box: v=w2c(S,co,o.matrix_world@Vector(c_)); xs.append(v.x*1440); ys.append((1-v.y)*1040)
    x0,x1,y0,y1=(min(xs),max(xs),min(ys),max(ys)) if xs else (0,1440,0,1040)
    print('THING',only,round(x0),round(y0),round(x1),round(y1))
for ps in passes:
    if only and only!='none':
        m_=30 if ps=='base' else 230; a_=[max(0,int(x0-m_)//2*2),max(0,int(y0-m_)//2*2),min(1440,int(x1+m_)//2*2),min(1040,(880 if ps=='base' else 1040))]
        S.render.use_border=S.render.use_crop_to_border=True; S.render.border_min_x,S.render.border_max_x=a_[0]/1440,a_[2]/1440; S.render.border_min_y,S.render.border_max_y=1-a_[3]/1040,1-a_[1]/1040
        print('CUT',only,ps,*a_)
    on=ps=='base'
    for o in base: o.hide_render=not on
    bg.inputs[0].default_value=W_E[0] if on else (0,0,0,1); bg.inputs[1].default_value=W_E[1] if on else 0
    for ms,k_ in ((LED,1),(GLOW,.24)):
        for g,m in ms.items():
            b=next(x for x in m.node_tree.nodes if x.type=='BSDF_PRINCIPLED'); b.inputs['Emission Strength'].default_value=(float(opt.get('led',18))*k_*{'case':1.5,'pump':1.2,'gpu':.9}.get(g,1) if (ps=='all' or g in ps.split('+')) else 0)
    S.view_settings.exposure=float(opt.get('exp',0)) if on else float(opt.get('lexp',0))
    S.render.filepath=os.path.join(os.getcwd(),f'{out}_{ps.replace("+","")}.png'); bpy.ops.render.render(write_still=True)
