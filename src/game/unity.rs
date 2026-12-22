//! Unity engine and Photon bindings: math types, engine classes and thin call wrappers.
//!
//! Every wrapper calls the method's unmanaged thunk, so it must run on a thread attached to the runtime (in practice, the Unity main thread inside a hook).
//! Value type arguments are boxed on the stack with [`Boxed`], value type results are unboxed from the returned object.

use std::fmt;
use std::ops::{Add, Mul, Neg, Sub};
use std::sync::OnceLock;

use super::binding::{call_thunk, mono_class};
use crate::mono::{
    ANY, Boxed, Image, MethodQuery::Params, MethodQuery::Signature, MonoBool, MonoClass, MonoError,
    MonoVTable, ObjPtr,
};

/// Failure of a call into managed code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CallError {
    /// A required object was null.
    Null(&'static str),
    /// The managed method threw an exception.
    Exception(&'static str),
    /// A managed method could not be found or compiled.
    Unavailable(&'static str),
}

impl fmt::Display for CallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Null(what) => write!(f, "{what} is null"),
            Self::Exception(method) => write!(f, "{method} threw an exception"),
            Self::Unavailable(method) => write!(f, "{method} is unavailable"),
        }
    }
}

impl std::error::Error for CallError {}

/// Result of a call into managed code.
pub(crate) type CallResult<T> = Result<T, CallError>;

/// Returns `Err(CallError::Null)` for a null object pointer.
pub(crate) fn require(object: ObjPtr, what: &'static str) -> CallResult<ObjPtr> {
    if object.is_null() {
        Err(CallError::Null(what))
    } else {
        Ok(object)
    }
}

/// `UnityEngine.Vector2`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Vector2 {
    pub(crate) x: f32,
    pub(crate) y: f32,
}

/// `UnityEngine.Vector3`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Vector3 {
    pub(crate) x: f32,
    pub(crate) y: f32,
    pub(crate) z: f32,
}

impl Vector3 {
    pub(crate) const ZERO: Self = Self::new(0.0, 0.0, 0.0);

    pub(crate) const fn new(x: f32, y: f32, z: f32) -> Self {
        Self { x, y, z }
    }

    /// Euclidean distance to `other`.
    pub(crate) fn distance(self, other: Self) -> f32 {
        (self - other).length()
    }

    /// Euclidean length.
    pub(crate) fn length(self) -> f32 {
        self.dot(self).sqrt()
    }

    pub(crate) fn dot(self, other: Self) -> f32 {
        self.x * other.x + self.y * other.y + self.z * other.z
    }

    /// Cross product with the usual component formula, as `Vector3.Cross`.
    pub(crate) fn cross(self, other: Self) -> Self {
        Self::new(
            self.y * other.z - self.z * other.y,
            self.z * other.x - self.x * other.z,
            self.x * other.y - self.y * other.x,
        )
    }
}

impl Add for Vector3 {
    type Output = Self;
    fn add(self, rhs: Self) -> Self {
        Self::new(self.x + rhs.x, self.y + rhs.y, self.z + rhs.z)
    }
}

impl Sub for Vector3 {
    type Output = Self;
    fn sub(self, rhs: Self) -> Self {
        Self::new(self.x - rhs.x, self.y - rhs.y, self.z - rhs.z)
    }
}

impl Mul<f32> for Vector3 {
    type Output = Self;
    fn mul(self, rhs: f32) -> Self {
        Self::new(self.x * rhs, self.y * rhs, self.z * rhs)
    }
}

impl Neg for Vector3 {
    type Output = Self;
    fn neg(self) -> Self {
        Self::new(-self.x, -self.y, -self.z)
    }
}

/// `UnityEngine.Quaternion`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Quaternion {
    pub(crate) x: f32,
    pub(crate) y: f32,
    pub(crate) z: f32,
    pub(crate) w: f32,
}

impl Quaternion {
    pub(crate) const IDENTITY: Self = Self {
        x: 0.0,
        y: 0.0,
        z: 0.0,
        w: 1.0,
    };
}

/// `UnityEngine.Color`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Color {
    pub(crate) r: f32,
    pub(crate) g: f32,
    pub(crate) b: f32,
    pub(crate) a: f32,
}

impl From<[f32; 4]> for Color {
    fn from([r, g, b, a]: [f32; 4]) -> Self {
        Self { r, g, b, a }
    }
}

/// `UnityEngine.Bounds`: an axis-aligned box given by its center and half size.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Bounds {
    pub(crate) center: Vector3,
    pub(crate) extents: Vector3,
}

impl Bounds {
    /// Creates bounds from a center and a full size.
    pub(crate) fn from_size(center: Vector3, size: Vector3) -> Self {
        Self {
            center,
            extents: size * 0.5,
        }
    }

    /// Grows the bounds to include `other`, like `Bounds.Encapsulate(Bounds)`.
    pub(crate) fn encapsulate(&mut self, other: Bounds) {
        let min = |a: Vector3, b: Vector3| Vector3::new(a.x.min(b.x), a.y.min(b.y), a.z.min(b.z));
        let max = |a: Vector3, b: Vector3| Vector3::new(a.x.max(b.x), a.y.max(b.y), a.z.max(b.z));
        let lo = min(self.center - self.extents, other.center - other.extents);
        let hi = max(self.center + self.extents, other.center + other.extents);
        self.center = (lo + hi) * 0.5;
        self.extents = (hi - lo) * 0.5;
    }

    /// The eight corners of the box.
    pub(crate) fn corners(&self) -> [Vector3; 8] {
        let (c, e) = (self.center, self.extents);
        [
            Vector3::new(c.x + e.x, c.y + e.y, c.z + e.z),
            Vector3::new(c.x + e.x, c.y + e.y, c.z - e.z),
            Vector3::new(c.x + e.x, c.y - e.y, c.z + e.z),
            Vector3::new(c.x + e.x, c.y - e.y, c.z - e.z),
            Vector3::new(c.x - e.x, c.y + e.y, c.z + e.z),
            Vector3::new(c.x - e.x, c.y + e.y, c.z - e.z),
            Vector3::new(c.x - e.x, c.y - e.y, c.z + e.z),
            Vector3::new(c.x - e.x, c.y - e.y, c.z - e.z),
        ]
    }
}

/// `UnityEngine.RaycastHit`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct RaycastHit {
    pub(crate) point: Vector3,
    pub(crate) normal: Vector3,
    pub(crate) face_id: u32,
    pub(crate) distance: f32,
    pub(crate) uv: Vector2,
    pub(crate) collider: i32,
}

/// Classes and vtables of the value types passed to thunks.
struct ValueTypes {
    single: usize,
    int32: usize,
    /// Class of `Photon.Pun.PhotonMessageInfo`, the last parameter of every RPC method.
    photon_message_info: usize,
    vector3: (usize, usize),
    quaternion: usize,
    color: usize,
    raycast_hit: usize,
}

static VALUE_TYPES: OnceLock<ValueTypes> = OnceLock::new();

fn value_types() -> &'static ValueTypes {
    VALUE_TYPES
        .get()
        .expect("value types are resolved together with the engine classes")
}

fn vtable(raw: usize) -> *mut MonoVTable {
    raw as *mut MonoVTable
}

/// Boxes a `Vector3` for a thunk argument.
pub(crate) fn boxed_vector3(value: Vector3) -> Boxed<Vector3> {
    Boxed::new(vtable(value_types().vector3.1), value)
}

/// Boxes a `Quaternion` for a thunk argument.
pub(crate) fn boxed_quaternion(value: Quaternion) -> Boxed<Quaternion> {
    Boxed::new(vtable(value_types().quaternion), value)
}

/// Class of `System.Single`, for heap boxing of RPC arguments.
pub(crate) fn single_class() -> *mut MonoClass {
    value_types().single as *mut MonoClass
}

/// Class of `System.Int32`, for heap boxing of RPC arguments.
pub(crate) fn int32_class() -> *mut MonoClass {
    value_types().int32 as *mut MonoClass
}

/// Class of `Photon.Pun.PhotonMessageInfo`, to pass an empty message info when an RPC method is called directly.
pub(crate) fn photon_message_info_class() -> *mut MonoClass {
    value_types().photon_message_info as *mut MonoClass
}

/// Class of `UnityEngine.Vector3`, for heap boxing of RPC arguments.
pub(crate) fn vector3_class() -> *mut MonoClass {
    value_types().vector3.0 as *mut MonoClass
}

fn resolve_value_types() -> Result<(), MonoError> {
    let core = Image::find(c"UnityEngine.CoreModule")?;
    let physics = Image::find(c"UnityEngine.PhysicsModule")?;
    let corlib = Image::find(c"mscorlib")?;
    let photon = Image::find(c"PhotonUnityNetworking")?;
    let vector3 = core.class(c"UnityEngine", c"Vector3")?;
    let types = ValueTypes {
        single: corlib.class(c"System", c"Single")?.raw() as usize,
        int32: corlib.class(c"System", c"Int32")?.raw() as usize,
        photon_message_info: photon.class(c"Photon.Pun", c"PhotonMessageInfo")?.raw() as usize,
        vector3: (vector3.raw() as usize, vector3.vtable()? as usize),
        quaternion: core.class(c"UnityEngine", c"Quaternion")?.vtable()? as usize,
        color: core.class(c"UnityEngine", c"Color")?.vtable()? as usize,
        raycast_hit: physics.class(c"UnityEngine", c"RaycastHit")?.vtable()? as usize,
    };
    let _ = VALUE_TYPES.set(types);
    Ok(())
}

mono_class! {
    /// `UnityEngine.Object`.
    pub(crate) struct Object in object = (c"UnityEngine.CoreModule", c"UnityEngine", c"Object") {
        field cached_ptr: usize = c"m_CachedPtr";
        method get_name = (c"get_name", Params(0));
        method set_hide_flags = (c"set_hideFlags", Params(1));
        method instantiate = (c"Instantiate", Signature("UnityEngine.Object(UnityEngine.Object,UnityEngine.Vector3,UnityEngine.Quaternion)"));
        method instantiate_in = (c"Instantiate", Signature("UnityEngine.Object(UnityEngine.Object,UnityEngine.Transform,System.Boolean)"));
        method destroy = (c"Destroy", Signature("System.Void(UnityEngine.Object)"));
    }
}

mono_class! {
    /// `UnityEngine.Component`.
    pub(crate) struct Component in component = (c"UnityEngine.CoreModule", c"UnityEngine", c"Component") {
        method get_transform = (c"get_transform", Params(0));
        method get_game_object = (c"get_gameObject", Params(0));
        method get_component = (c"GetComponent", Signature("UnityEngine.Component(System.Type)"));
        method get_components_in_children = (c"GetComponentsInChildren", Signature("UnityEngine.Component[](System.Type,System.Boolean)"));
    }
}

mono_class! {
    /// `UnityEngine.Behaviour`.
    pub(crate) struct Behaviour in behaviour = (c"UnityEngine.CoreModule", c"UnityEngine", c"Behaviour") {
        method get_enabled = (c"get_enabled", Params(0));
        method set_enabled = (c"set_enabled", Params(1));
    }
}

mono_class! {
    /// `UnityEngine.Transform`.
    pub(crate) struct Transform in transform = (c"UnityEngine.CoreModule", c"UnityEngine", c"Transform") {
        method get_position = (c"get_position", Params(0));
        method set_position = (c"set_position", Params(1));
        method get_forward = (c"get_forward", Params(0));
        method get_up = (c"get_up", Params(0));
        method set_local_position = (c"set_localPosition", Params(1));
        method get_parent = (c"get_parent", Params(0));
        method set_parent = (c"SetParent", Signature("System.Void(UnityEngine.Transform,System.Boolean)"));
        method get_child = (c"GetChild", Params(1));
        method get_child_count = (c"get_childCount", Params(0));
        method set_local_scale_method = (c"set_localScale", Params(1));
        method get_rotation = (c"get_rotation", Params(0));
        method transform_point = (c"TransformPoint", Signature("UnityEngine.Vector3(UnityEngine.Vector3)"));
        method is_child_of_method = (c"IsChildOf", Params(1));
    }
}

mono_class! {
    /// `UnityEngine.GameObject`.
    pub(crate) struct GameObject in game_object = (c"UnityEngine.CoreModule", c"UnityEngine", c"GameObject") {
        method ctor = (c".ctor", Params(0));
        method set_active_method = (c"SetActive", Params(1));
        method get_transform = (c"get_transform", Params(0));
        method get_component = (c"GetComponent", Signature("UnityEngine.Component(System.Type)"));
        method add_component = (c"AddComponent", Signature("UnityEngine.Component(System.Type)"));
        method compare_tag = (c"CompareTag", Signature("System.Boolean(System.String)"));
        method get_active_in_hierarchy = (c"get_activeInHierarchy", Params(0));
    }
}

mono_class! {
    /// `UnityEngine.Camera`.
    pub(crate) struct Camera in camera = (c"UnityEngine.CoreModule", c"UnityEngine", c"Camera") {
        method world_to_screen_point = (c"WorldToScreenPoint", Signature("UnityEngine.Vector3(UnityEngine.Vector3)"));
        method get_pixel_width = (c"get_pixelWidth", Params(0));
        method get_pixel_height = (c"get_pixelHeight", Params(0));
        method get_far_clip_plane = (c"get_farClipPlane", Params(0));
        method set_far_clip_plane = (c"set_farClipPlane", Params(1));
        method get_field_of_view = (c"get_fieldOfView", Params(0));
        method set_field_of_view = (c"set_fieldOfView", Params(1));
        method add_command_buffer = (c"AddCommandBuffer", Params(2));
        method fire_on_pre_render = (c"FireOnPreRender", Params(1));
    }
}

mono_class! {
    /// `UnityEngine.Rendering.CameraEvent`.
    pub(crate) struct CameraEvent in camera_event = (c"UnityEngine.CoreModule", c"UnityEngine.Rendering", c"CameraEvent") {
        literal after_everything = c"AfterEverything";
    }
}

mono_class! {
    /// `UnityEngine.Application`.
    pub(crate) struct Application in application = (c"UnityEngine.CoreModule", c"UnityEngine", c"Application") {
        method get_version = (c"get_version", Params(0));
        method get_persistent_data_path = (c"get_persistentDataPath", Params(0));
    }
}

mono_class! {
    /// `UnityEngine.Screen`.
    pub(crate) struct Screen in screen = (c"UnityEngine.CoreModule", c"UnityEngine", c"Screen") {
        method get_width = (c"get_width", Params(0));
        method get_height = (c"get_height", Params(0));
    }
}

mono_class! {
    /// `UnityEngine.Collider`.
    pub(crate) struct Collider in collider = (c"UnityEngine.PhysicsModule", c"UnityEngine", c"Collider") {
        method get_bounds = (c"get_bounds", Params(0));
        method get_enabled = (c"get_enabled", Params(0));
        method get_is_trigger = (c"get_isTrigger", Params(0));
        method get_attached_rigidbody = (c"get_attachedRigidbody", Params(0));
    }
}

mono_class! {
    /// `UnityEngine.BoxCollider`.
    pub(crate) struct BoxCollider in box_collider = (c"UnityEngine.PhysicsModule", c"UnityEngine", c"BoxCollider") {
        method get_center = (c"get_center", Params(0));
        method get_size = (c"get_size", Params(0));
    }
}

mono_class! {
    /// `UnityEngine.SphereCollider`.
    pub(crate) struct SphereCollider in sphere_collider = (c"UnityEngine.PhysicsModule", c"UnityEngine", c"SphereCollider") {
        method get_center = (c"get_center", Params(0));
        method get_radius = (c"get_radius", Params(0));
    }
}

mono_class! {
    /// `UnityEngine.CapsuleCollider`.
    pub(crate) struct CapsuleCollider in capsule_collider = (c"UnityEngine.PhysicsModule", c"UnityEngine", c"CapsuleCollider") {
        method get_center = (c"get_center", Params(0));
        method get_radius = (c"get_radius", Params(0));
        method get_height = (c"get_height", Params(0));
        method get_direction = (c"get_direction", Params(0));
    }
}

mono_class! {
    /// `UnityEngine.MeshCollider`.
    pub(crate) struct MeshCollider in mesh_collider = (c"UnityEngine.PhysicsModule", c"UnityEngine", c"MeshCollider") {
        method get_shared_mesh = (c"get_sharedMesh", Params(0));
    }
}

mono_class! {
    /// `UnityEngine.Rigidbody`.
    pub(crate) struct Rigidbody in rigidbody = (c"UnityEngine.PhysicsModule", c"UnityEngine", c"Rigidbody") {
        method get_linear_velocity = (c"get_linearVelocity", Params(0));
        method set_linear_velocity = (c"set_linearVelocity", Params(1));
        method set_angular_velocity = (c"set_angularVelocity", Params(1));
        method get_position = (c"get_position", Params(0));
        method get_mass = (c"get_mass", Params(0));
    }
}

mono_class! {
    /// `UnityEngine.Mesh`.
    pub(crate) struct Mesh in mesh = (c"UnityEngine.CoreModule", c"UnityEngine", c"Mesh") {
        method get_bounds = (c"get_bounds", Params(0));
    }
}

mono_class! {
    /// `UnityEngine.MeshFilter`.
    pub(crate) struct MeshFilter in mesh_filter = (c"UnityEngine.CoreModule", c"UnityEngine", c"MeshFilter") {
        method get_shared_mesh = (c"get_sharedMesh", Params(0));
    }
}

mono_class! {
    /// `UnityEngine.LayerMask`.
    pub(crate) struct LayerMask in layer_mask = (c"UnityEngine.CoreModule", c"UnityEngine", c"LayerMask") {
        method name_to_layer = (c"NameToLayer", Params(1));
    }
}

mono_class! {
    /// `UnityEngine.Physics`.
    pub(crate) struct Physics in physics = (c"UnityEngine.PhysicsModule", c"UnityEngine", c"Physics") {
        method sphere_cast_all = (c"SphereCastAll", Signature("UnityEngine.RaycastHit[](UnityEngine.Vector3,System.Single,UnityEngine.Vector3,System.Single,System.Int32)"));
        method raycast_all_method = (c"RaycastAll", Signature("UnityEngine.RaycastHit[](UnityEngine.Vector3,UnityEngine.Vector3,System.Single,System.Int32,UnityEngine.QueryTriggerInteraction)"));
        method raycast = (c"Raycast", Signature("System.Boolean(UnityEngine.Vector3,UnityEngine.Vector3,UnityEngine.RaycastHit&,System.Single,System.Int32,UnityEngine.QueryTriggerInteraction)"));
    }
}

mono_class! {
    /// `UnityEngine.RaycastHit`, used only for its methods; the data is [`RaycastHit`].
    pub(crate) struct RaycastHitClass in raycast_hit = (c"UnityEngine.PhysicsModule", c"UnityEngine", c"RaycastHit") {
        method get_transform = (c"get_transform", Params(0));
    }
}

mono_class! {
    /// `UnityEngine.Renderer`.
    pub(crate) struct Renderer in renderer = (c"UnityEngine.CoreModule", c"UnityEngine", c"Renderer") {
        method get_enabled = (c"get_enabled", Params(0));
        method set_enabled = (c"set_enabled", Params(1));
        method set_material = (c"set_material", Params(1));
        method set_sorting_order = (c"set_sortingOrder", Params(1));
    }
}

mono_class! {
    /// `UnityEngine.MeshRenderer`.
    pub(crate) struct MeshRenderer in mesh_renderer = (c"UnityEngine.CoreModule", c"UnityEngine", c"MeshRenderer") {}
}

mono_class! {
    /// `UnityEngine.SkinnedMeshRenderer`: animated meshes such as enemy models.
    pub(crate) struct SkinnedMeshRenderer in skinned_mesh_renderer = (c"UnityEngine.CoreModule", c"UnityEngine", c"SkinnedMeshRenderer") {}
}

mono_class! {
    /// `UnityEngine.LineRenderer`.
    pub(crate) struct LineRenderer in line_renderer = (c"UnityEngine.CoreModule", c"UnityEngine", c"LineRenderer") {
        method set_start_width = (c"set_startWidth", Params(1));
        method set_end_width = (c"set_endWidth", Params(1));
        method set_position_count = (c"set_positionCount", Params(1));
        method set_position = (c"SetPosition", Params(2));
    }
}

mono_class! {
    /// `UnityEngine.Material`.
    pub(crate) struct Material in material = (c"UnityEngine.CoreModule", c"UnityEngine", c"Material") {
        method ctor = (c".ctor", Signature("System.Void(UnityEngine.Shader)"));
        method set_color = (c"set_color", Params(1));
        method set_int = (c"SetInt", Signature("System.Void(System.String,System.Int32)"));
    }
}

mono_class! {
    /// `UnityEngine.Shader`.
    pub(crate) struct Shader in shader = (c"UnityEngine.CoreModule", c"UnityEngine", c"Shader") {
        method find = (c"Find", Params(1));
    }
}

mono_class! {
    /// `UnityEngine.Rendering.CommandBuffer`.
    pub(crate) struct CommandBuffer in command_buffer = (c"UnityEngine.CoreModule", c"UnityEngine.Rendering", c"CommandBuffer") {
        method clear = (c"Clear", Params(0));
        method draw_renderer = (c"DrawRenderer", Signature("System.Void(UnityEngine.Renderer,UnityEngine.Material)"));
    }
}

mono_class! {
    /// `UnityEngine.Light`.
    pub(crate) struct Light in light = (c"UnityEngine.CoreModule", c"UnityEngine", c"Light") {
        method get_intensity = (c"get_intensity", Params(0));
        method set_intensity = (c"set_intensity", Params(1));
        method get_spot_angle = (c"get_spotAngle", Params(0));
        method set_spot_angle = (c"set_spotAngle", Params(1));
    }
}

mono_class! {
    /// `UnityEngine.Rendering.PostProcessing.PostProcessLayer`.
    pub(crate) struct PostProcessLayer in post_process_layer = (c"Unity.Postprocessing.Runtime", c"UnityEngine.Rendering.PostProcessing", c"PostProcessLayer") {
        field legacy_before_reflections: CommandBuffer = c"m_LegacyCmdBufferBeforeReflections";
        field legacy_before_lighting: CommandBuffer = c"m_LegacyCmdBufferBeforeLighting";
        field legacy_opaque: CommandBuffer = c"m_LegacyCmdBufferOpaque";
        field legacy: CommandBuffer = c"m_LegacyCmdBuffer";
        method build_command_buffers = (c"BuildCommandBuffers", Params(0));
    }
}

mono_class! {
    /// `Photon.Pun.PhotonNetwork`.
    pub(crate) struct PhotonNetwork in photon_network = (c"PhotonUnityNetworking", c"Photon.Pun", c"PhotonNetwork") {
        method instantiate_room_object = (c"InstantiateRoomObject", ANY);
    }
}

mono_class! {
    /// `Photon.Pun.PhotonView`.
    pub(crate) struct PhotonView in photon_view = (c"PhotonUnityNetworking", c"Photon.Pun", c"PhotonView") {
        field scene_view_id: i32 = c"sceneViewId";
        method rpc = (c"RPC", Signature("System.Void(System.String,Photon.Pun.RpcTarget,System.Object[])"));
    }
}

mono_class! {
    /// `UnityEngine.LowLevel.PlayerLoop`.
    pub(crate) struct PlayerLoop in player_loop = (c"UnityEngine.CoreModule", c"UnityEngine.LowLevel", c"PlayerLoop") {
        method get_default_player_loop = (c"GetDefaultPlayerLoop", Params(0));
    }
}

/// `Photon.Pun.RpcTarget.All`.
pub(crate) const RPC_TARGET_ALL: i32 = 0;
/// `HideFlags.DontUnloadUnusedAsset`.
const HIDE_FLAGS_DONT_UNLOAD: i32 = 32;

/// Resolves every engine binding and value type.
///
/// # Errors
///
/// Returns every failed binding at once (see [`MonoError::collect`]), so a single launch reports all names that changed in the game.
pub(crate) fn resolve_all() -> Result<(), MonoError> {
    MonoError::collect([
        resolve_value_types(),
        Object::resolve(),
        Component::resolve(),
        Behaviour::resolve(),
        Transform::resolve(),
        GameObject::resolve(),
        Camera::resolve(),
        CameraEvent::resolve(),
        Screen::resolve(),
        Application::resolve(),
        Collider::resolve(),
        BoxCollider::resolve(),
        SphereCollider::resolve(),
        CapsuleCollider::resolve(),
        MeshCollider::resolve(),
        Rigidbody::resolve(),
        Mesh::resolve(),
        MeshFilter::resolve(),
        LayerMask::resolve(),
        Physics::resolve(),
        RaycastHitClass::resolve(),
        Renderer::resolve(),
        MeshRenderer::resolve(),
        SkinnedMeshRenderer::resolve(),
        LineRenderer::resolve(),
        Material::resolve(),
        Shader::resolve(),
        CommandBuffer::resolve(),
        Light::resolve(),
        PostProcessLayer::resolve(),
        PhotonNetwork::resolve(),
        PhotonView::resolve(),
        PlayerLoop::resolve(),
    ])
}

impl Object {
    /// `Object.name`.
    pub(crate) fn name_of(object: ObjPtr) -> CallResult<Option<String>> {
        let object = require(object, "Object")?;
        // SAFETY: attached thread; `get_name` is `string (Object)`.
        let name = unsafe {
            call_thunk!(
                Self::get_name(),
                "Object.get_name",
                fn(ObjPtr) -> ObjPtr,
                (object)
            )
        }?;
        // SAFETY: the thunk returned null or a live string.
        Ok(unsafe { crate::mono::read_string(name) })
    }

    /// `Object.Instantiate(original, position, rotation)`.
    pub(crate) fn instantiate_at(
        original: ObjPtr,
        position: Vector3,
        rotation: Quaternion,
    ) -> CallResult<ObjPtr> {
        let original = require(original, "prefab")?;
        let position = boxed_vector3(position);
        let rotation = boxed_quaternion(rotation);
        // SAFETY: attached thread; the signature was selected by its exact managed signature.
        unsafe {
            call_thunk!(
                Self::instantiate(),
                "Object.Instantiate",
                fn(ObjPtr, *const Boxed<Vector3>, *const Boxed<Quaternion>) -> ObjPtr,
                (original, position.as_ptr(), rotation.as_ptr())
            )
        }
    }

    /// `Object.Instantiate(original, parent, false)`: a copy of `original` under `parent`, at the same local position.
    ///
    /// For a component, the whole game object is copied and the matching component of the copy is returned.
    pub(crate) fn instantiate_under(original: ObjPtr, parent: Transform) -> CallResult<ObjPtr> {
        let original = require(original, "Object")?;
        // SAFETY: attached thread; the overload was selected by its exact managed signature, `Object (Object, Transform, bool)`.
        unsafe {
            call_thunk!(
                Self::instantiate_in(),
                "Object.Instantiate",
                fn(ObjPtr, Transform, MonoBool) -> ObjPtr,
                (original, parent, 0)
            )
        }
    }

    /// `Object.Destroy(object)`: Unity destroys the object at the end of the frame.
    pub(crate) fn destroy_later(object: ObjPtr) -> CallResult<()> {
        let object = require(object, "Object")?;
        // SAFETY: attached thread; this `Destroy` overload is `void (Object)`.
        unsafe {
            call_thunk!(
                Self::destroy(),
                "Object.Destroy",
                fn(ObjPtr) -> (),
                (object)
            )
        }
    }

    /// Whether `object` is not null and not destroyed, like `(bool)object` in C#.
    ///
    /// Reads the native pointer that Unity clears when it destroys an object, so no managed code runs and objects of an unloaded scene are safe to test.
    ///
    /// # Safety
    ///
    /// `object` must be null or a live managed object of a `UnityEngine.Object` type.
    pub(crate) unsafe fn is_alive(object: ObjPtr) -> bool {
        // SAFETY: guaranteed by the caller; every `UnityEngine.Object` has the field at the resolved offset.
        !object.is_null() && unsafe { Object(object).cached_ptr().read() } != 0
    }

    /// Marks an object so Unity does not unload it as an unused asset.
    pub(crate) fn keep_alive(object: ObjPtr) -> CallResult<()> {
        let object = require(object, "Object")?;
        // SAFETY: attached thread; `set_hideFlags` is `void (Object, HideFlags)` and HideFlags is an int enum.
        unsafe {
            call_thunk!(
                Self::set_hide_flags(),
                "Object.set_hideFlags",
                fn(ObjPtr, i32) -> (),
                (object, HIDE_FLAGS_DONT_UNLOAD)
            )
        }
    }
}

impl Component {
    /// `Component.transform` of any component.
    pub(crate) fn transform_of(component: ObjPtr) -> CallResult<Transform> {
        let component = require(component, "Component")?;
        // SAFETY: attached thread; `get_transform` is `Transform (Component)`.
        unsafe {
            call_thunk!(
                Self::get_transform(),
                "Component.get_transform",
                fn(ObjPtr) -> Transform,
                (component)
            )
        }
    }

    /// `Component.gameObject` of any component.
    pub(crate) fn game_object_of(component: ObjPtr) -> CallResult<GameObject> {
        let component = require(component, "Component")?;
        // SAFETY: attached thread; `get_gameObject` is `GameObject (Component)`.
        unsafe {
            call_thunk!(
                Self::get_game_object(),
                "Component.get_gameObject",
                fn(ObjPtr) -> GameObject,
                (component)
            )
        }
    }

    /// `Component.GetComponent(type)`.
    pub(crate) fn component_of(component: ObjPtr, ty: ObjPtr) -> CallResult<ObjPtr> {
        let component = require(component, "Component")?;
        // SAFETY: attached thread; the overload was selected by its exact managed signature.
        unsafe {
            call_thunk!(
                Self::get_component(),
                "Component.GetComponent",
                fn(ObjPtr, ObjPtr) -> ObjPtr,
                (component, ty)
            )
        }
    }

    /// `Component.GetComponentsInChildren(type, includeInactive)`; returns the array object.
    pub(crate) fn components_in_children_of(
        component: ObjPtr,
        ty: ObjPtr,
        include_inactive: bool,
    ) -> CallResult<ObjPtr> {
        let component = require(component, "Component")?;
        // SAFETY: attached thread; the overload was selected by its exact managed signature.
        unsafe {
            call_thunk!(
                Self::get_components_in_children(),
                "Component.GetComponentsInChildren",
                fn(ObjPtr, ObjPtr, MonoBool) -> ObjPtr,
                (component, ty, MonoBool::from(include_inactive))
            )
        }
    }
}

impl Behaviour {
    /// `Behaviour.enabled` of any behaviour.
    pub(crate) fn is_enabled(behaviour: ObjPtr) -> CallResult<bool> {
        let behaviour = require(behaviour, "Behaviour")?;
        // SAFETY: attached thread; `get_enabled` is `bool (Behaviour)`.
        let value = unsafe {
            call_thunk!(
                Self::get_enabled(),
                "Behaviour.get_enabled",
                fn(ObjPtr) -> MonoBool,
                (behaviour)
            )
        }?;
        Ok(value != 0)
    }
}

impl Transform {
    fn vector(self, method: crate::mono::Method, label: &'static str) -> CallResult<Vector3> {
        let transform = require(self.0, "Transform")?;
        // SAFETY: attached thread; the getters used with this helper are `Vector3 (Transform)`, returned boxed by the thunk.
        let boxed = unsafe {
            call_thunk!(
                method,
                "Transform getter",
                fn(ObjPtr) -> *const Boxed<Vector3>,
                (transform)
            )
        }?;
        // SAFETY: the thunk returns a boxed Vector3.
        unsafe { Boxed::unbox(boxed) }.ok_or(CallError::Null(label))
    }

    /// World position.
    pub(crate) fn position(self) -> CallResult<Vector3> {
        self.vector(Self::get_position(), "Transform.position")
    }

    /// Forward direction.
    pub(crate) fn forward(self) -> CallResult<Vector3> {
        self.vector(Self::get_forward(), "Transform.forward")
    }

    /// Up direction.
    pub(crate) fn up(self) -> CallResult<Vector3> {
        self.vector(Self::get_up(), "Transform.up")
    }

    /// Sets the world position.
    pub(crate) fn set_world_position(self, value: Vector3) -> CallResult<()> {
        let transform = require(self.0, "Transform")?;
        let value = boxed_vector3(value);
        // SAFETY: attached thread; `set_position` is `void (Transform, Vector3)`.
        unsafe {
            call_thunk!(
                Self::set_position(),
                "Transform.set_position",
                fn(ObjPtr, *const Boxed<Vector3>) -> (),
                (transform, value.as_ptr())
            )
        }
    }

    /// Sets the position relative to the parent.
    pub(crate) fn set_local(self, value: Vector3) -> CallResult<()> {
        let transform = require(self.0, "Transform")?;
        let value = boxed_vector3(value);
        // SAFETY: attached thread; `set_localPosition` is `void (Transform, Vector3)`.
        unsafe {
            call_thunk!(
                Self::set_local_position(),
                "Transform.set_localPosition",
                fn(ObjPtr, *const Boxed<Vector3>) -> (),
                (transform, value.as_ptr())
            )
        }
    }

    /// `Transform.localScale = value`.
    pub(crate) fn set_local_scale(self, value: Vector3) -> CallResult<()> {
        let transform = require(self.0, "Transform")?;
        let value = boxed_vector3(value);
        // SAFETY: attached thread; `set_localScale` is `void (Transform, Vector3)`.
        unsafe {
            call_thunk!(
                Self::set_local_scale_method(),
                "Transform.set_localScale",
                fn(ObjPtr, *const Boxed<Vector3>) -> (),
                (transform, value.as_ptr())
            )
        }
    }

    /// `Transform.parent`; null for a root object.
    pub(crate) fn parent(self) -> CallResult<Transform> {
        let transform = require(self.0, "Transform")?;
        // SAFETY: attached thread; `get_parent` is `Transform (Transform)`.
        unsafe {
            call_thunk!(
                Self::get_parent(),
                "Transform.get_parent",
                fn(ObjPtr) -> Transform,
                (transform)
            )
        }
    }

    /// `Transform.SetParent(parent, false)`: moves the object under `parent`, or to the scene root for a null one, keeping its local position, rotation and scale.
    pub(crate) fn reparent(self, parent: Transform) -> CallResult<()> {
        let transform = require(self.0, "Transform")?;
        // SAFETY: attached thread; this `SetParent` overload is `void (Transform, Transform, bool)` and accepts a null parent.
        unsafe {
            call_thunk!(
                Self::set_parent(),
                "Transform.SetParent",
                fn(ObjPtr, Transform, MonoBool) -> (),
                (transform, parent, 0)
            )
        }
    }

    /// `Transform.GetChild(index)`.
    pub(crate) fn child(self, index: i32) -> CallResult<Transform> {
        let transform = require(self.0, "Transform")?;
        // SAFETY: attached thread; `GetChild` is `Transform (Transform, int)`.
        unsafe {
            call_thunk!(
                Self::get_child(),
                "Transform.GetChild",
                fn(ObjPtr, i32) -> Transform,
                (transform, index)
            )
        }
    }

    /// `Transform.childCount`.
    pub(crate) fn child_count(self) -> CallResult<i32> {
        let transform = require(self.0, "Transform")?;
        // SAFETY: attached thread; `get_childCount` is `int (Transform)`.
        unsafe {
            call_thunk!(
                Self::get_child_count(),
                "Transform.get_childCount",
                fn(ObjPtr) -> i32,
                (transform)
            )
        }
    }
}

impl GameObject {
    /// `new GameObject()`: an empty, active object at the root of the active scene.
    pub(crate) fn create() -> CallResult<GameObject> {
        // SAFETY: attached thread; GameObject is a reference type, the constructor runs right after allocation.
        let object = require(
            unsafe { crate::mono::alloc_object(Self::class()) },
            "GameObject",
        )?;
        // SAFETY: attached thread; the parameterless constructor is `void (GameObject)`.
        unsafe { call_thunk!(Self::ctor(), "GameObject..ctor", fn(ObjPtr) -> (), (object)) }?;
        Ok(GameObject(object))
    }

    /// `GameObject.SetActive(active)`.
    pub(crate) fn set_active(self, active: bool) -> CallResult<()> {
        let object = require(self.0, "GameObject")?;
        // SAFETY: attached thread; `SetActive` is `void (GameObject, bool)`.
        unsafe {
            call_thunk!(
                Self::set_active_method(),
                "GameObject.SetActive",
                fn(ObjPtr, MonoBool) -> (),
                (object, MonoBool::from(active))
            )
        }
    }

    /// `GameObject.activeInHierarchy`: whether the object and all its parents are active.
    pub(crate) fn active_in_hierarchy(self) -> CallResult<bool> {
        get_plain::<MonoBool>(
            self.0,
            Self::get_active_in_hierarchy(),
            "GameObject.activeInHierarchy",
        )
        .map(|value| value != 0)
    }

    /// `GameObject.transform`.
    pub(crate) fn transform(self) -> CallResult<Transform> {
        let object = require(self.0, "GameObject")?;
        // SAFETY: attached thread; `get_transform` is `Transform (GameObject)`.
        unsafe {
            call_thunk!(
                Self::get_transform(),
                "GameObject.get_transform",
                fn(ObjPtr) -> Transform,
                (object)
            )
        }
    }

    /// `GameObject.GetComponent(type)`.
    pub(crate) fn component(self, ty: ObjPtr) -> CallResult<ObjPtr> {
        let object = require(self.0, "GameObject")?;
        // SAFETY: attached thread; the overload was selected by its exact managed signature.
        unsafe {
            call_thunk!(
                Self::get_component(),
                "GameObject.GetComponent",
                fn(ObjPtr, ObjPtr) -> ObjPtr,
                (object, ty)
            )
        }
    }

    /// `GameObject.AddComponent(type)`.
    pub(crate) fn add(self, ty: ObjPtr) -> CallResult<ObjPtr> {
        let object = require(self.0, "GameObject")?;
        // SAFETY: attached thread; the overload was selected by its exact managed signature.
        unsafe {
            call_thunk!(
                Self::add_component(),
                "GameObject.AddComponent",
                fn(ObjPtr, ObjPtr) -> ObjPtr,
                (object, ty)
            )
        }
    }

    /// `GameObject.CompareTag(tag)`.
    pub(crate) fn has_tag(self, tag: ObjPtr) -> CallResult<bool> {
        let object = require(self.0, "GameObject")?;
        // SAFETY: attached thread; the overload was selected by its exact managed signature.
        let value = unsafe {
            call_thunk!(
                Self::compare_tag(),
                "GameObject.CompareTag",
                fn(ObjPtr, ObjPtr) -> MonoBool,
                (object, tag)
            )
        }?;
        Ok(value != 0)
    }
}

impl Camera {
    /// `Camera.WorldToScreenPoint(position)`: pixel coordinates with the origin at the bottom left and depth in `z`.
    pub(crate) fn world_to_screen(self, position: Vector3) -> CallResult<Vector3> {
        let camera = require(self.0, "Camera")?;
        let position = boxed_vector3(position);
        // SAFETY: attached thread; the overload was selected by its exact managed signature.
        let boxed = unsafe {
            call_thunk!(
                Self::world_to_screen_point(),
                "Camera.WorldToScreenPoint",
                fn(ObjPtr, *const Boxed<Vector3>) -> *const Boxed<Vector3>,
                (camera, position.as_ptr())
            )
        }?;
        // SAFETY: the thunk returns a boxed Vector3.
        unsafe { Boxed::unbox(boxed) }.ok_or(CallError::Null("Camera.WorldToScreenPoint"))
    }

    fn int(self, method: crate::mono::Method) -> CallResult<i32> {
        let camera = require(self.0, "Camera")?;
        // SAFETY: attached thread; the getters used with this helper are `int (Camera)`.
        unsafe { call_thunk!(method, "Camera int getter", fn(ObjPtr) -> i32, (camera)) }
    }

    fn float(self, method: crate::mono::Method) -> CallResult<f32> {
        let camera = require(self.0, "Camera")?;
        // SAFETY: attached thread; the getters used with this helper are `float (Camera)`.
        unsafe { call_thunk!(method, "Camera float getter", fn(ObjPtr) -> f32, (camera)) }
    }

    fn set_float(self, method: crate::mono::Method, value: f32) -> CallResult<()> {
        let camera = require(self.0, "Camera")?;
        // SAFETY: attached thread; the setters used with this helper are `void (Camera, float)`.
        unsafe {
            call_thunk!(
                method,
                "Camera float setter",
                fn(ObjPtr, f32) -> (),
                (camera, value)
            )
        }
    }

    /// Render target width in pixels.
    pub(crate) fn pixel_width(self) -> CallResult<i32> {
        self.int(Self::get_pixel_width())
    }

    /// Render target height in pixels.
    pub(crate) fn pixel_height(self) -> CallResult<i32> {
        self.int(Self::get_pixel_height())
    }

    /// Far clipping plane distance.
    pub(crate) fn far_clip(self) -> CallResult<f32> {
        self.float(Self::get_far_clip_plane())
    }

    /// Sets the far clipping plane distance.
    pub(crate) fn set_far_clip(self, value: f32) -> CallResult<()> {
        self.set_float(Self::set_far_clip_plane(), value)
    }

    /// Vertical field of view in degrees.
    pub(crate) fn fov(self) -> CallResult<f32> {
        self.float(Self::get_field_of_view())
    }

    /// Sets the vertical field of view in degrees.
    pub(crate) fn set_fov(self, value: f32) -> CallResult<()> {
        self.set_float(Self::set_field_of_view(), value)
    }

    /// `Camera.AddCommandBuffer(evt, buffer)`.
    pub(crate) fn add_buffer(self, event: i32, buffer: CommandBuffer) -> CallResult<()> {
        let camera = require(self.0, "Camera")?;
        // SAFETY: attached thread; `AddCommandBuffer` is `void (Camera, CameraEvent, CommandBuffer)` and CameraEvent is an int enum.
        unsafe {
            call_thunk!(
                Self::add_command_buffer(),
                "Camera.AddCommandBuffer",
                fn(ObjPtr, i32, CommandBuffer) -> (),
                (camera, event, buffer)
            )
        }
    }
}

impl Application {
    /// `Application.version`: the version of the running game.
    pub(crate) fn game_version() -> CallResult<Option<String>> {
        // SAFETY: attached thread; the getter is static `string ()`.
        let version = unsafe {
            call_thunk!(
                Self::get_version(),
                "Application.get_version",
                fn() -> ObjPtr,
                ()
            )
        }?;
        // SAFETY: the thunk returned null or a live string.
        Ok(unsafe { crate::mono::read_string(version) })
    }

    /// `Application.persistentDataPath`: the folder where the game keeps its save files.
    pub(crate) fn persistent_data_path() -> CallResult<Option<String>> {
        // SAFETY: attached thread; the getter is static `string ()`.
        let path = unsafe {
            call_thunk!(
                Self::get_persistent_data_path(),
                "Application.get_persistentDataPath",
                fn() -> ObjPtr,
                ()
            )
        }?;
        // SAFETY: the thunk returned null or a live string.
        Ok(unsafe { crate::mono::read_string(path) })
    }
}
impl Screen {
    /// `(Screen.width, Screen.height)`.
    pub(crate) fn size() -> CallResult<(i32, i32)> {
        // SAFETY: attached thread; both getters are static `int ()`.
        unsafe {
            let width = call_thunk!(Self::get_width(), "Screen.get_width", fn() -> i32, ())?;
            let height = call_thunk!(Self::get_height(), "Screen.get_height", fn() -> i32, ())?;
            Ok((width, height))
        }
    }
}

impl Collider {
    /// World-space bounds of a collider.
    pub(crate) fn bounds_of(collider: ObjPtr) -> CallResult<Bounds> {
        let collider = require(collider, "Collider")?;
        // SAFETY: attached thread; `get_bounds` is `Bounds (Collider)`, returned boxed.
        let boxed = unsafe {
            call_thunk!(
                Self::get_bounds(),
                "Collider.get_bounds",
                fn(ObjPtr) -> *const Boxed<Bounds>,
                (collider)
            )
        }?;
        // SAFETY: the thunk returns a boxed Bounds.
        unsafe { Boxed::unbox(boxed) }.ok_or(CallError::Null("Collider.get_bounds"))
    }
}

/// Calls a getter of `object` that returns a value type, which the thunk returns boxed.
fn get_value<T: Copy>(
    object: ObjPtr,
    method: crate::mono::Method,
    label: &'static str,
) -> CallResult<T> {
    let object = require(object, label)?;
    // SAFETY: attached thread; callers pass getters of the form `T (object)` for a value type with the layout of `T`, which the thunk returns boxed.
    let boxed = unsafe {
        call_thunk!(
            method,
            "value getter",
            fn(ObjPtr) -> *const Boxed<T>,
            (object)
        )
    }?;
    // SAFETY: the thunk returned null or a boxed `T`.
    unsafe { Boxed::unbox(boxed) }.ok_or(CallError::Null(label))
}

/// Calls a getter of `object` that returns a primitive (`float`, `int`, `bool`) or an object reference, which the thunk returns unboxed.
fn get_plain<T: Copy>(
    object: ObjPtr,
    method: crate::mono::Method,
    label: &'static str,
) -> CallResult<T> {
    let object = require(object, label)?;
    // SAFETY: attached thread; callers pass getters of the form `T (object)` whose return type matches `T`.
    unsafe { call_thunk!(method, "getter", fn(ObjPtr) -> T, (object)) }
}

/// Calls a setter of `object` that takes a `Vector3`.
fn set_vector3(
    object: ObjPtr,
    method: crate::mono::Method,
    label: &'static str,
    value: Vector3,
) -> CallResult<()> {
    let object = require(object, label)?;
    let value = boxed_vector3(value);
    // SAFETY: attached thread; callers pass setters of the form `void (object, Vector3)`.
    unsafe {
        call_thunk!(
            method,
            "Vector3 setter",
            fn(ObjPtr, *const Boxed<Vector3>) -> (),
            (object, value.as_ptr())
        )
    }
}

impl Transform {
    /// World rotation.
    pub(crate) fn rotation(self) -> CallResult<Quaternion> {
        get_value(self.0, Self::get_rotation(), "Transform.rotation")
    }

    /// `Transform.IsChildOf`: whether this transform is `parent` or one of its descendants.
    pub(crate) fn is_child_of(self, parent: Transform) -> CallResult<bool> {
        let transform = require(self.0, "Transform")?;
        let parent = require(parent.0, "Transform")?;
        // SAFETY: attached thread; `IsChildOf` is `bool (Transform, Transform)`.
        let value = unsafe {
            call_thunk!(
                Self::is_child_of_method(),
                "Transform.IsChildOf",
                fn(ObjPtr, ObjPtr) -> MonoBool,
                (transform, parent)
            )
        }?;
        Ok(value != 0)
    }

    /// `Transform.TransformPoint`: a point from local into world space, with position, rotation and scale.
    pub(crate) fn point_to_world(self, local: Vector3) -> CallResult<Vector3> {
        let transform = require(self.0, "Transform")?;
        let local = boxed_vector3(local);
        // SAFETY: attached thread; the overload was selected by its exact managed signature and returns the Vector3 boxed.
        let boxed = unsafe {
            call_thunk!(
                Self::transform_point(),
                "Transform.TransformPoint",
                fn(ObjPtr, *const Boxed<Vector3>) -> *const Boxed<Vector3>,
                (transform, local.as_ptr())
            )
        }?;
        // SAFETY: the thunk returned null or a boxed Vector3.
        unsafe { Boxed::unbox(boxed) }.ok_or(CallError::Null("Transform.TransformPoint"))
    }
}

impl Collider {
    /// `Collider.enabled`.
    pub(crate) fn is_enabled(collider: ObjPtr) -> CallResult<bool> {
        get_plain::<MonoBool>(collider, Self::get_enabled(), "Collider.enabled").map(|v| v != 0)
    }

    /// `Collider.isTrigger`.
    pub(crate) fn is_trigger(collider: ObjPtr) -> CallResult<bool> {
        get_plain::<MonoBool>(collider, Self::get_is_trigger(), "Collider.isTrigger")
            .map(|v| v != 0)
    }

    /// `Collider.attachedRigidbody`, possibly null.
    pub(crate) fn attached_rigidbody(collider: ObjPtr) -> CallResult<ObjPtr> {
        get_plain(
            collider,
            Self::get_attached_rigidbody(),
            "Collider.attachedRigidbody",
        )
    }
}

impl BoxCollider {
    /// `(center, size)` in the collider's local space.
    pub(crate) fn shape(collider: ObjPtr) -> CallResult<(Vector3, Vector3)> {
        Ok((
            get_value(collider, Self::get_center(), "BoxCollider.center")?,
            get_value(collider, Self::get_size(), "BoxCollider.size")?,
        ))
    }
}

impl SphereCollider {
    /// `(center, radius)` in the collider's local space.
    pub(crate) fn shape(collider: ObjPtr) -> CallResult<(Vector3, f32)> {
        Ok((
            get_value(collider, Self::get_center(), "SphereCollider.center")?,
            get_plain(collider, Self::get_radius(), "SphereCollider.radius")?,
        ))
    }
}

impl CapsuleCollider {
    /// `(center, radius, height, direction)` in the collider's local space; `height` includes the caps and `direction` is the index of the capsule axis.
    pub(crate) fn shape(collider: ObjPtr) -> CallResult<(Vector3, f32, f32, i32)> {
        Ok((
            get_value(collider, Self::get_center(), "CapsuleCollider.center")?,
            get_plain(collider, Self::get_radius(), "CapsuleCollider.radius")?,
            get_plain(collider, Self::get_height(), "CapsuleCollider.height")?,
            get_plain(collider, Self::get_direction(), "CapsuleCollider.direction")?,
        ))
    }
}

impl MeshCollider {
    /// `MeshCollider.sharedMesh`, possibly null.
    pub(crate) fn mesh(collider: ObjPtr) -> CallResult<ObjPtr> {
        get_plain(collider, Self::get_shared_mesh(), "MeshCollider.sharedMesh")
    }
}

impl MeshFilter {
    /// `MeshFilter.sharedMesh`, possibly null.
    pub(crate) fn mesh(filter: ObjPtr) -> CallResult<ObjPtr> {
        get_plain(filter, Self::get_shared_mesh(), "MeshFilter.sharedMesh")
    }
}

impl Mesh {
    /// Bounds of a mesh in its local space; available even when the mesh data is not readable.
    pub(crate) fn bounds_of(mesh: ObjPtr) -> CallResult<Bounds> {
        get_value(mesh, Self::get_bounds(), "Mesh.bounds")
    }
}

impl Rigidbody {
    /// `Rigidbody.linearVelocity`.
    pub(crate) fn velocity(body: ObjPtr) -> CallResult<Vector3> {
        get_value(
            body,
            Self::get_linear_velocity(),
            "Rigidbody.linearVelocity",
        )
    }

    /// `Rigidbody.position`.
    pub(crate) fn position(body: ObjPtr) -> CallResult<Vector3> {
        get_value(body, Self::get_position(), "Rigidbody.position")
    }

    /// `Rigidbody.mass`.
    pub(crate) fn mass(body: ObjPtr) -> CallResult<f32> {
        get_plain(body, Self::get_mass(), "Rigidbody.mass")
    }

    /// Clears the linear and angular velocity.
    pub(crate) fn stop(body: ObjPtr) -> CallResult<()> {
        set_vector3(
            body,
            Self::set_linear_velocity(),
            "Rigidbody.linearVelocity",
            Vector3::ZERO,
        )?;
        set_vector3(
            body,
            Self::set_angular_velocity(),
            "Rigidbody.angularVelocity",
            Vector3::ZERO,
        )
    }
}

impl LayerMask {
    /// `1 << LayerMask.NameToLayer(name)`, or `0` for an unknown layer.
    pub(crate) fn bit_of(name: &str) -> CallResult<i32> {
        let name = require(crate::mono::new_string(name), "layer name")?;
        // SAFETY: attached thread; `NameToLayer` is static `int (string)`.
        let layer = unsafe {
            call_thunk!(
                Self::name_to_layer(),
                "LayerMask.NameToLayer",
                fn(ObjPtr) -> i32,
                (name)
            )
        }?;
        Ok(if (0..32).contains(&layer) {
            1 << layer
        } else {
            0
        })
    }
}

impl Physics {
    /// `Physics.RaycastAll(origin, direction, maxDistance, layerMask, QueryTriggerInteraction.Ignore)`: every hit along the ray, nearest first.
    pub(crate) fn raycast_all(
        origin: Vector3,
        direction: Vector3,
        max_distance: f32,
        layer_mask: i32,
    ) -> CallResult<Vec<RaycastHit>> {
        /// `QueryTriggerInteraction.Ignore`.
        const IGNORE_TRIGGERS: i32 = 1;
        let origin = boxed_vector3(origin);
        let direction = boxed_vector3(direction);
        // SAFETY: attached thread; the overload was selected by its exact managed signature.
        let array = unsafe {
            call_thunk!(
                Self::raycast_all_method(),
                "Physics.RaycastAll",
                fn(*const Boxed<Vector3>, *const Boxed<Vector3>, f32, i32, i32) -> ObjPtr,
                (
                    origin.as_ptr(),
                    direction.as_ptr(),
                    max_distance,
                    layer_mask,
                    IGNORE_TRIGGERS
                )
            )
        }?;
        // SAFETY: the thunk returned null or a live `RaycastHit[]`, copied before any managed code runs.
        let mut hits = unsafe { crate::mono::array_slice::<RaycastHit>(array) }.to_vec();
        // Unity does not order the hits.
        hits.sort_by(|a, b| a.distance.total_cmp(&b.distance));
        Ok(hits)
    }

    /// `Physics.SphereCastAll(origin, radius, direction, maxDistance, layerMask)`; returns the `RaycastHit[]` array object.
    pub(crate) fn sphere_cast(
        origin: Vector3,
        radius: f32,
        direction: Vector3,
        max_distance: f32,
        layer_mask: i32,
    ) -> CallResult<ObjPtr> {
        let origin = boxed_vector3(origin);
        let direction = boxed_vector3(direction);
        // SAFETY: attached thread; the overload was selected by its exact managed signature.
        unsafe {
            call_thunk!(
                Self::sphere_cast_all(),
                "Physics.SphereCastAll",
                fn(*const Boxed<Vector3>, f32, *const Boxed<Vector3>, f32, i32) -> ObjPtr,
                (
                    origin.as_ptr(),
                    radius,
                    direction.as_ptr(),
                    max_distance,
                    layer_mask
                )
            )
        }
    }
}

impl RaycastHitClass {
    /// `RaycastHit.transform` of a hit.
    pub(crate) fn transform_of(hit: RaycastHit) -> CallResult<Transform> {
        let boxed = Boxed::new(vtable(value_types().raycast_hit), hit);
        // SAFETY: attached thread; instance methods of value types take `this` boxed in their thunk.
        unsafe {
            call_thunk!(
                Self::get_transform(),
                "RaycastHit.get_transform",
                fn(*const Boxed<RaycastHit>) -> Transform,
                (boxed.as_ptr())
            )
        }
    }
}

impl Renderer {
    /// `Renderer.enabled` of any renderer.
    pub(crate) fn is_enabled(renderer: ObjPtr) -> CallResult<bool> {
        let renderer = require(renderer, "Renderer")?;
        // SAFETY: attached thread; `get_enabled` is `bool (Renderer)`.
        let value = unsafe {
            call_thunk!(
                Self::get_enabled(),
                "Renderer.get_enabled",
                fn(ObjPtr) -> MonoBool,
                (renderer)
            )
        }?;
        Ok(value != 0)
    }

    /// Sets `Renderer.enabled`.
    pub(crate) fn set_enabled_of(renderer: ObjPtr, enabled: bool) -> CallResult<()> {
        let renderer = require(renderer, "Renderer")?;
        // SAFETY: attached thread; `set_enabled` is `void (Renderer, bool)`.
        unsafe {
            call_thunk!(
                Self::set_enabled(),
                "Renderer.set_enabled",
                fn(ObjPtr, MonoBool) -> (),
                (renderer, MonoBool::from(enabled))
            )
        }
    }

    /// Sets `Renderer.material`.
    pub(crate) fn set_material_of(renderer: ObjPtr, material: Material) -> CallResult<()> {
        let renderer = require(renderer, "Renderer")?;
        // SAFETY: attached thread; `set_material` is `void (Renderer, Material)`.
        unsafe {
            call_thunk!(
                Self::set_material(),
                "Renderer.set_material",
                fn(ObjPtr, Material) -> (),
                (renderer, material)
            )
        }
    }

    /// Sets `Renderer.sortingOrder`.
    pub(crate) fn set_sorting_order_of(renderer: ObjPtr, order: i32) -> CallResult<()> {
        let renderer = require(renderer, "Renderer")?;
        // SAFETY: attached thread; `set_sortingOrder` is `void (Renderer, int)`.
        unsafe {
            call_thunk!(
                Self::set_sorting_order(),
                "Renderer.set_sortingOrder",
                fn(ObjPtr, i32) -> (),
                (renderer, order)
            )
        }
    }
}

impl LineRenderer {
    /// Sets start and end width.
    pub(crate) fn set_width(self, width: f32) -> CallResult<()> {
        let line = require(self.0, "LineRenderer")?;
        // SAFETY: attached thread; both setters are `void (LineRenderer, float)`.
        unsafe {
            call_thunk!(
                Self::set_start_width(),
                "LineRenderer.set_startWidth",
                fn(ObjPtr, f32) -> (),
                (line, width)
            )?;
            call_thunk!(
                Self::set_end_width(),
                "LineRenderer.set_endWidth",
                fn(ObjPtr, f32) -> (),
                (line, width)
            )
        }
    }

    /// Sets the number of points.
    pub(crate) fn set_count(self, count: i32) -> CallResult<()> {
        let line = require(self.0, "LineRenderer")?;
        // SAFETY: attached thread; `set_positionCount` is `void (LineRenderer, int)`.
        unsafe {
            call_thunk!(
                Self::set_position_count(),
                "LineRenderer.set_positionCount",
                fn(ObjPtr, i32) -> (),
                (line, count)
            )
        }
    }

    /// Sets point `index`.
    pub(crate) fn set_point(self, index: i32, position: Vector3) -> CallResult<()> {
        let line = require(self.0, "LineRenderer")?;
        let position = boxed_vector3(position);
        // SAFETY: attached thread; `SetPosition` is `void (LineRenderer, int, Vector3)`.
        unsafe {
            call_thunk!(
                Self::set_position(),
                "LineRenderer.SetPosition",
                fn(ObjPtr, i32, *const Boxed<Vector3>) -> (),
                (line, index, position.as_ptr())
            )
        }
    }
}

impl Material {
    /// Creates `new Material(shader)` that Unity will not unload.
    pub(crate) fn create(shader: ObjPtr) -> CallResult<Material> {
        let shader = require(shader, "Shader")?;
        // SAFETY: attached thread; Material is a reference type, the constructor runs right after allocation.
        let material = require(
            unsafe { crate::mono::alloc_object(Self::class()) },
            "Material",
        )?;
        // SAFETY: attached thread; the constructor overload was selected by its exact managed signature.
        unsafe {
            call_thunk!(
                Self::ctor(),
                "Material..ctor",
                fn(ObjPtr, ObjPtr) -> (),
                (material, shader)
            )
        }?;
        // SAFETY: `material` is live and attached thread.
        unsafe { crate::mono::pin(material) };
        Object::keep_alive(material)?;
        Ok(Material(material))
    }

    /// Sets the main color.
    pub(crate) fn set_main_color(self, color: Color) -> CallResult<()> {
        let material = require(self.0, "Material")?;
        let color = Boxed::new(vtable(value_types().color), color);
        // SAFETY: attached thread; `set_color` is `void (Material, Color)`.
        unsafe {
            call_thunk!(
                Self::set_color(),
                "Material.set_color",
                fn(ObjPtr, *const Boxed<Color>) -> (),
                (material, color.as_ptr())
            )
        }
    }

    /// `Material.SetInt(name, value)`.
    pub(crate) fn set_int_property(self, name: &str, value: i32) -> CallResult<()> {
        let material = require(self.0, "Material")?;
        let name = require(crate::mono::new_string(name), "property name")?;
        // SAFETY: attached thread; the overload was selected by its exact managed signature.
        unsafe {
            call_thunk!(
                Self::set_int(),
                "Material.SetInt",
                fn(ObjPtr, ObjPtr, i32) -> (),
                (material, name, value)
            )
        }
    }
}

impl Shader {
    /// `Shader.Find(name)`.
    pub(crate) fn find_by_name(name: &str) -> CallResult<ObjPtr> {
        let name = require(crate::mono::new_string(name), "shader name")?;
        // SAFETY: attached thread; `Find` is `Shader (string)`.
        let shader =
            unsafe { call_thunk!(Self::find(), "Shader.Find", fn(ObjPtr) -> ObjPtr, (name)) }?;
        require(shader, "Shader")
    }
}

impl CommandBuffer {
    /// Creates a command buffer that is kept alive for the process lifetime.
    pub(crate) fn create() -> CallResult<CommandBuffer> {
        // SAFETY: attached thread; CommandBuffer has a public parameterless constructor.
        let buffer = require(
            unsafe { crate::mono::new_object(Self::class()) },
            "CommandBuffer",
        )?;
        // SAFETY: `buffer` is live.
        unsafe { crate::mono::pin(buffer) };
        Ok(CommandBuffer(buffer))
    }

    /// Removes all recorded commands.
    pub(crate) fn clear_all(self) -> CallResult<()> {
        let buffer = require(self.0, "CommandBuffer")?;
        // SAFETY: attached thread; `Clear` is `void (CommandBuffer)`.
        unsafe {
            call_thunk!(
                Self::clear(),
                "CommandBuffer.Clear",
                fn(ObjPtr) -> (),
                (buffer)
            )
        }
    }

    /// Records drawing `renderer` with `material`.
    pub(crate) fn draw(self, renderer: ObjPtr, material: Material) -> CallResult<()> {
        let buffer = require(self.0, "CommandBuffer")?;
        let renderer = require(renderer, "Renderer")?;
        // SAFETY: attached thread; the overload was selected by its exact managed signature.
        unsafe {
            call_thunk!(
                Self::draw_renderer(),
                "CommandBuffer.DrawRenderer",
                fn(ObjPtr, ObjPtr, Material) -> (),
                (buffer, renderer, material)
            )
        }
    }
}

impl Light {
    /// Current intensity.
    pub(crate) fn intensity(self) -> CallResult<f32> {
        let light = require(self.0, "Light")?;
        // SAFETY: attached thread; `get_intensity` is `float (Light)`.
        unsafe {
            call_thunk!(
                Self::get_intensity(),
                "Light.get_intensity",
                fn(ObjPtr) -> f32,
                (light)
            )
        }
    }

    /// Sets the intensity.
    pub(crate) fn set_intensity_value(self, value: f32) -> CallResult<()> {
        let light = require(self.0, "Light")?;
        // SAFETY: attached thread; `set_intensity` is `void (Light, float)`.
        unsafe {
            call_thunk!(
                Self::set_intensity(),
                "Light.set_intensity",
                fn(ObjPtr, f32) -> (),
                (light, value)
            )
        }
    }

    /// Current spot angle in degrees.
    pub(crate) fn spot_angle(self) -> CallResult<f32> {
        let light = require(self.0, "Light")?;
        // SAFETY: attached thread; `get_spotAngle` is `float (Light)`.
        unsafe {
            call_thunk!(
                Self::get_spot_angle(),
                "Light.get_spotAngle",
                fn(ObjPtr) -> f32,
                (light)
            )
        }
    }

    /// Sets the spot angle in degrees.
    pub(crate) fn set_spot_angle_value(self, value: f32) -> CallResult<()> {
        let light = require(self.0, "Light")?;
        // SAFETY: attached thread; `set_spotAngle` is `void (Light, float)`.
        unsafe {
            call_thunk!(
                Self::set_spot_angle(),
                "Light.set_spotAngle",
                fn(ObjPtr, f32) -> (),
                (light, value)
            )
        }
    }
}

impl PhotonNetwork {
    /// `PhotonNetwork.InstantiateRoomObject(prefabName, position, rotation)`; only the master client may call it.
    pub(crate) fn instantiate_room(
        prefab_name: ObjPtr,
        position: Vector3,
        rotation: Quaternion,
    ) -> CallResult<ObjPtr> {
        let name = require(prefab_name, "prefab name")?;
        let position = boxed_vector3(position);
        let rotation = boxed_quaternion(rotation);
        // SAFETY: attached thread; the method is `GameObject (string, Vector3, Quaternion, byte group, object[] data)`.
        unsafe {
            call_thunk!(
                Self::instantiate_room_object(),
                "PhotonNetwork.InstantiateRoomObject",
                fn(ObjPtr, *const Boxed<Vector3>, *const Boxed<Quaternion>, u8, ObjPtr) -> ObjPtr,
                (
                    name,
                    position.as_ptr(),
                    rotation.as_ptr(),
                    0,
                    std::ptr::null_mut()
                )
            )
        }
    }
}

impl PhotonView {
    /// `PhotonView.RPC(methodName, target, parameters)`.
    pub(crate) fn send_rpc(self, method: &str, target: i32, parameters: ObjPtr) -> CallResult<()> {
        let view = require(self.0, "PhotonView")?;
        let method = require(crate::mono::new_string(method), "RPC name")?;
        // SAFETY: attached thread; the overload was selected by its exact managed signature and RpcTarget is an int enum.
        unsafe {
            call_thunk!(
                Self::rpc(),
                "PhotonView.RPC",
                fn(ObjPtr, ObjPtr, i32, ObjPtr) -> (),
                (view, method, target, parameters)
            )
        }
    }
}

impl PlayerLoop {
    /// Returns a pointer to the unboxed default `PlayerLoopSystem` value.
    pub(crate) fn default_loop() -> CallResult<*const u8> {
        // SAFETY: attached thread; `GetDefaultPlayerLoop` is static and returns the struct boxed.
        let boxed = unsafe {
            call_thunk!(
                Self::get_default_player_loop(),
                "PlayerLoop.GetDefaultPlayerLoop",
                fn() -> ObjPtr,
                ()
            )
        }?;
        let boxed = require(boxed, "PlayerLoopSystem")?;
        Ok(boxed.cast::<u8>().wrapping_add(crate::mono::OBJECT_HEADER))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encapsulate_grows_to_cover_both() {
        let mut a = Bounds::from_size(Vector3::ZERO, Vector3::new(2.0, 2.0, 2.0));
        a.encapsulate(Bounds::from_size(
            Vector3::new(4.0, 0.0, 0.0),
            Vector3::new(2.0, 2.0, 2.0),
        ));
        assert_eq!(a.center, Vector3::new(2.0, 0.0, 0.0));
        assert_eq!(a.extents, Vector3::new(3.0, 1.0, 1.0));
    }

    #[test]
    fn vector_math() {
        let v = Vector3::new(3.0, 4.0, 0.0);
        assert_eq!(v.distance(Vector3::ZERO), 5.0);
        assert_eq!(-v * 2.0, Vector3::new(-6.0, -8.0, 0.0));
    }
}
