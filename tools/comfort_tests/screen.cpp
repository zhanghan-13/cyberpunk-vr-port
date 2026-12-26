// Two solid-colour eyes submitted to the real OpenXR compositor. The route,
// pose, size, eye visibility and exit drain come from comfort_screen.rs.
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#define XR_USE_GRAPHICS_API_D3D12
#define XR_USE_PLATFORM_WIN32
#include <windows.h>
#include <d3d12.h>
#include <dxgi1_4.h>
#include <wrl/client.h>
#include <openxr/openxr.h>
#include <openxr/openxr_platform.h>
#include <cmath>
#include <cstdio>
#include <fstream>
#include <stdexcept>
#include <string>
#include <vector>

using Microsoft::WRL::ComPtr;
extern "C" bool screen_begin(bool, uint64_t, const XrPosef*, uint64_t, const XrSwapchainSubImage*, XrCompositionLayerQuad*);
extern "C" void screen_submitted(uint64_t);

#define CHECK(test) do { if (!(test)) throw std::runtime_error(#test); } while (0)
#define CALL(expr) do { auto result = (expr); if (result < 0) \
    throw std::runtime_error(std::string(#expr) + " returned " + std::to_string(result)); } while (0)

// The simulator consumes its public command files asynchronously.
void publish(const char* name, const std::string& json) {
    std::ofstream file("command.tmp");
    file << json;
    file.close();
    CHECK(file.good() && MoveFileExA("command.tmp", name, MOVEFILE_REPLACE_EXISTING));
}

constexpr int sizePx = 1024;
struct Eye {
    XrSwapchain chain{};
    std::vector<XrSwapchainImageD3D12KHR> images;
};

int main() try {
    FILE* log{};
    CHECK(freopen_s(&log, "probe.log", "w", stdout) == 0);
    setbuf(stdout, nullptr);
    const char* ext = XR_KHR_D3D12_ENABLE_EXTENSION_NAME;
    XrInstanceCreateInfo ci{XR_TYPE_INSTANCE_CREATE_INFO};
    ci.applicationInfo = {"Comfort screen test", 1, "D3D12", 1, XR_MAKE_VERSION(1, 0, 0)};
    ci.enabledExtensionCount = 1;
    ci.enabledExtensionNames = &ext;
    XrInstance instance{};
    CALL(xrCreateInstance(&ci, &instance));
    XrInstanceProperties props{XR_TYPE_INSTANCE_PROPERTIES};
    CALL(xrGetInstanceProperties(instance, &props));
    printf("Runtime %s\n", props.runtimeName);
    CHECK(std::string(props.runtimeName).find("OpenXR Simulator") != std::string::npos);
    XrSystemGetInfo sys{XR_TYPE_SYSTEM_GET_INFO, nullptr, XR_FORM_FACTOR_HEAD_MOUNTED_DISPLAY};
    XrSystemId system{};
    CALL(xrGetSystem(instance, &sys, &system));
    PFN_xrGetD3D12GraphicsRequirementsKHR requirements{};
    CALL(xrGetInstanceProcAddr(instance, "xrGetD3D12GraphicsRequirementsKHR", reinterpret_cast<PFN_xrVoidFunction*>(&requirements)));
    XrGraphicsRequirementsD3D12KHR req{XR_TYPE_GRAPHICS_REQUIREMENTS_D3D12_KHR};
    CALL(requirements(instance, system, &req));

    ComPtr<IDXGIFactory4> factory;
    ComPtr<IDXGIAdapter> adapter;
    ComPtr<ID3D12Device> device;
    ComPtr<ID3D12CommandQueue> queue;
    ComPtr<ID3D12CommandAllocator> allocator;
    ComPtr<ID3D12GraphicsCommandList> commands;
    ComPtr<ID3D12DescriptorHeap> heap;
    ComPtr<ID3D12Fence> fence;
    CALL(CreateDXGIFactory1(IID_PPV_ARGS(&factory)));
    CALL(factory->EnumAdapterByLuid(req.adapterLuid, IID_PPV_ARGS(&adapter)));
    CALL(D3D12CreateDevice(adapter.Get(), req.minFeatureLevel, IID_PPV_ARGS(&device)));
    D3D12_COMMAND_QUEUE_DESC desc{};
    CALL(device->CreateCommandQueue(&desc, IID_PPV_ARGS(&queue)));
    CALL(device->CreateCommandAllocator(desc.Type, IID_PPV_ARGS(&allocator)));
    CALL(device->CreateCommandList(0, desc.Type, allocator.Get(), nullptr, IID_PPV_ARGS(&commands)));
    CALL(commands->Close());
    D3D12_DESCRIPTOR_HEAP_DESC rtvDesc{D3D12_DESCRIPTOR_HEAP_TYPE_RTV, 2};
    CALL(device->CreateDescriptorHeap(&rtvDesc, IID_PPV_ARGS(&heap)));
    CALL(device->CreateFence(0, D3D12_FENCE_FLAG_NONE, IID_PPV_ARGS(&fence)));
    HANDLE completed = CreateEventW(nullptr, FALSE, FALSE, nullptr);
    CHECK(completed);

    XrGraphicsBindingD3D12KHR binding{XR_TYPE_GRAPHICS_BINDING_D3D12_KHR, nullptr, device.Get(), queue.Get()};
    XrSessionCreateInfo sessionInfo{XR_TYPE_SESSION_CREATE_INFO, &binding, 0, system};
    XrSession session{};
    CALL(xrCreateSession(instance, &sessionInfo, &session));
    XrSpace local{}, view{};
    XrReferenceSpaceCreateInfo space{XR_TYPE_REFERENCE_SPACE_CREATE_INFO};
    space.poseInReferenceSpace.orientation.w = 1;
    space.referenceSpaceType = XR_REFERENCE_SPACE_TYPE_LOCAL;
    CALL(xrCreateReferenceSpace(session, &space, &local));
    space.referenceSpaceType = XR_REFERENCE_SPACE_TYPE_VIEW;
    CALL(xrCreateReferenceSpace(session, &space, &view));
    Eye eyes[2];
    XrSwapchainCreateInfo sc{XR_TYPE_SWAPCHAIN_CREATE_INFO};
    sc.usageFlags = XR_SWAPCHAIN_USAGE_COLOR_ATTACHMENT_BIT | XR_SWAPCHAIN_USAGE_SAMPLED_BIT;
    sc.format = DXGI_FORMAT_R8G8B8A8_UNORM_SRGB;
    sc.width = sc.height = sizePx;
    sc.sampleCount = sc.faceCount = sc.arraySize = sc.mipCount = 1;
    for (auto& eye : eyes) {
        CALL(xrCreateSwapchain(session, &sc, &eye.chain));
        uint32_t count{};
        CALL(xrEnumerateSwapchainImages(eye.chain, 0, &count, nullptr));
        eye.images.resize(count, {XR_TYPE_SWAPCHAIN_IMAGE_D3D12_KHR});
        CALL(xrEnumerateSwapchainImages(eye.chain, count, &count, reinterpret_cast<XrSwapchainImageBaseHeader*>(eye.images.data())));
    }
    constexpr auto stereo = XR_VIEW_CONFIGURATION_TYPE_PRIMARY_STEREO;
    XrSessionState state = XR_SESSION_STATE_UNKNOWN;
    auto poll = [&]() {
        XrEventDataBuffer event{XR_TYPE_EVENT_DATA_BUFFER};
        while (xrPollEvent(instance, &event) == XR_SUCCESS) {
            if (event.type == XR_TYPE_EVENT_DATA_SESSION_STATE_CHANGED)
                state = reinterpret_cast<XrEventDataSessionStateChanged*>(&event)->state;
            event = {XR_TYPE_EVENT_DATA_BUFFER};
        }
    };
    for (int i = 0; i < 200 && state != XR_SESSION_STATE_READY; ++i) { poll(); Sleep(5); }
    CHECK(state == XR_SESSION_STATE_READY);
    XrSessionBeginInfo begin{XR_TYPE_SESSION_BEGIN_INFO, nullptr, stereo};
    CALL(xrBeginSession(session, &begin));
    struct Phase { const char* label; bool screen; float x, yaw; };
    uint64_t serial = 0, quadCount = 0;
    for (auto phase : {Phase{"before", false}, Phase{"center", true}, Phase{"shift", true, .32f},
                       Phase{"turn", true, 0, .24f}, Phase{"restored", true}, Phase{"after", false}}) {
        publish("head_pose_command.json", "{\"x\":" + std::to_string(phase.x) +
            ",\"y\":1.7,\"z\":0,\"yaw\":" + std::to_string(phase.yaw) + ",\"pitch\":0,\"roll\":0}");
        const std::string status = "screenshot_status." + std::string(phase.label) + ".json";
        bool requested = false;
        int stable = 0;
        for (int frame = 0; frame < 240 && GetFileAttributesA(status.c_str()) == INVALID_FILE_ATTRIBUTES; ++frame) {
            ++serial;
            poll();
            XrFrameWaitInfo wait{XR_TYPE_FRAME_WAIT_INFO};
            XrFrameState fs{XR_TYPE_FRAME_STATE};
            CALL(xrWaitFrame(session, &wait, &fs));
            XrFrameBeginInfo start{XR_TYPE_FRAME_BEGIN_INFO};
            CALL(xrBeginFrame(session, &start));
            XrSpaceLocation head{XR_TYPE_SPACE_LOCATION};
            CALL(xrLocateSpace(view, local, fs.predictedDisplayTime, &head));
            XrViewLocateInfo locate{XR_TYPE_VIEW_LOCATE_INFO, nullptr, stereo, fs.predictedDisplayTime, local};
            XrViewState vs{XR_TYPE_VIEW_STATE};
            XrView views[2] = {{XR_TYPE_VIEW}, {XR_TYPE_VIEW}};
            uint32_t n{};
            CALL(xrLocateViews(session, &locate, &vs, 2, &n, views));
            CHECK(n == 2 && fs.shouldRender);
            XrCompositionLayerProjectionView pv[2]{};
            CALL(allocator->Reset());
            CALL(commands->Reset(allocator.Get(), nullptr));
            auto rtv = heap->GetCPUDescriptorHandleForHeapStart();
            for (int i = 0; i < 2; ++i) {
                auto& eye = eyes[i];
                uint32_t idx{};
                XrSwapchainImageAcquireInfo acquire{XR_TYPE_SWAPCHAIN_IMAGE_ACQUIRE_INFO};
                XrSwapchainImageWaitInfo ready{XR_TYPE_SWAPCHAIN_IMAGE_WAIT_INFO, nullptr, XR_INFINITE_DURATION};
                CALL(xrAcquireSwapchainImage(eye.chain, &acquire, &idx));
                CALL(xrWaitSwapchainImage(eye.chain, &ready));
                D3D12_RENDER_TARGET_VIEW_DESC target{};
                target.Format = static_cast<DXGI_FORMAT>(sc.format);
                target.ViewDimension = D3D12_RTV_DIMENSION_TEXTURE2D;
                device->CreateRenderTargetView(eye.images.at(idx).texture, &target, rtv);
                const float colours[2][4] = {{.03f, .22f, .9f, 1}, {.84f, .22f, .04f, 1}};
                commands->ClearRenderTargetView(rtv, colours[i], 0, nullptr);
                rtv.ptr += device->GetDescriptorHandleIncrementSize(rtvDesc.Type);
                pv[i] = {XR_TYPE_COMPOSITION_LAYER_PROJECTION_VIEW, nullptr, views[i].pose, views[i].fov,
                         {eye.chain, {{0, 0}, {sizePx, sizePx}}, 0}};
            }
            CALL(commands->Close());
            ID3D12CommandList* lists[] = {commands.Get()};
            queue->ExecuteCommandLists(1, lists);
            CALL(queue->Signal(fence.Get(), serial));
            CALL(fence->SetEventOnCompletion(serial, completed));
            CHECK(WaitForSingleObject(completed, 5000) == WAIT_OBJECT_0);
            XrSwapchainImageReleaseInfo release{XR_TYPE_SWAPCHAIN_IMAGE_RELEASE_INFO};
            for (auto& eye : eyes) CALL(xrReleaseSwapchainImage(eye.chain, &release));
            XrCompositionLayerProjection projection{XR_TYPE_COMPOSITION_LAYER_PROJECTION, nullptr, 0, local, 2, pv};
            XrCompositionLayerQuad quad{XR_TYPE_COMPOSITION_LAYER_QUAD};
            bool active = screen_begin(phase.screen, reinterpret_cast<uint64_t>(local), &head.pose, serial, &pv[0].subImage, &quad);
            if (active) {
                ++quadCount;
                CHECK(!quad.next && !quad.layerFlags && quad.eyeVisibility == XR_EYE_VISIBILITY_BOTH);
                CHECK(quad.space == local && quad.subImage.swapchain == eyes[0].chain);
            }
            const auto* layer = active ? reinterpret_cast<const XrCompositionLayerBaseHeader*>(&quad)
                                       : reinterpret_cast<const XrCompositionLayerBaseHeader*>(&projection);
            if (state == XR_SESSION_STATE_FOCUSED && active == phase.screen &&
                std::abs(head.pose.position.x - phase.x) < .01f &&
                std::abs(head.pose.orientation.y - std::sin(.5f * phase.yaw)) < .01f) ++stable;
            else stable = 0;
            if (stable >= 8 && !requested) {
                publish("screenshot_request.json", "{\"eye\":\"both\",\"layer\":\"projection\",\"capture_id\":\"" +
                    std::string(phase.label) + "\"}");
                requested = true;
            }
            XrFrameEndInfo end{XR_TYPE_FRAME_END_INFO, nullptr, fs.predictedDisplayTime,
                                XR_ENVIRONMENT_BLEND_MODE_OPAQUE, 1, &layer};
            CALL(xrEndFrame(session, &end));
            screen_submitted(serial);
        }
        CHECK(requested && GetFileAttributesA(status.c_str()) != INVALID_FILE_ATTRIBUTES);
        printf("%s: %llu frames, %llu quad-only\n", phase.label, serial, quadCount);
    }
    CALL(device->GetDeviceRemovedReason());
    CALL(xrRequestExitSession(session));
    CALL(xrEndSession(session));
    for (auto& eye : eyes) CALL(xrDestroySwapchain(eye.chain));
    CALL(xrDestroySpace(view));
    CALL(xrDestroySpace(local));
    CALL(xrDestroySession(session));
    CALL(xrDestroyInstance(instance));
    CloseHandle(completed);
    return 0;
} catch (const std::exception& error) {
    fprintf(stderr, "Screen probe failed at %s\n", error.what());
    return 1;
}
