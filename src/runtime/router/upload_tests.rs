use super::*;

#[tokio::test]
async fn ctx_upload_checks_size_and_content_and_storage_inline_serves_only_raster() {
    use crate::permissions::Permissions;
    use crate::runtime::OrbRuntime;

    let rt = OrbRuntime::new(PathBuf::from("."), Permissions::default(), None, Vec::new()).unwrap();
    let script = r##"
        local router = require("ob:router")
        local storage = require("ob:storage")
        local json = require("ob:json")
        local PNG = "\137PNG\r\n\26\n\0\0\0\rIHDR"

        local app = router.new()
            :post("/avatar", function(ctx)
                local file, resp = ctx:upload("avatar", { max_size = "1kb", types = { "image/*" } })
                if resp then return resp end
                return ctx:json({ type = file.type, size = file.size, name = file.filename })
            end)
            :get("/img", function(ctx)
                local data = ctx.query.kind == "svg"
                    and '<svg xmlns="http://www.w3.org/2000/svg"><script>1</script></svg>'
                    or PNG
                local resp, why = storage.inline(data)
                if not resp then return ctx:problem(404, why) end
                return resp
            end)

        local function send(filename, declared, data)
            local b = "XB"
            local body = table.concat({
                "--" .. b,
                'Content-Disposition: form-data; name="avatar"; filename="' .. filename .. '"',
                "Content-Type: " .. declared, "", data, "--" .. b .. "--", "",
            }, "\r\n")
            return app:handle({ method = "POST", path = "/avatar", query = {}, body = body,
                headers = { ["content-type"] = "multipart/form-data; boundary=" .. b } })
        end

        local ok = send("a.png", "image/png", PNG)
        assert(ok.status == 200, ok.body)
        assert(json.decode(ok.body).type == "image/png")

        local big = send("a.png", "image/png", PNG .. string.rep("x", 2000))
        assert(big.status == 413, "too large: " .. big.status)
        assert(json.decode(big.body).code == "upload_too_large")

        local pdf = send("a.png", "image/png", "%PDF-1.7 body")
        assert(pdf.status == 415, "wrong type")

        local svg = send("a.png", "image/png", '<svg xmlns="x"><script>1</script></svg>')
        assert(svg.status == 415, "svg is not an image/* upload")

        local exe = send("photo.png", "image/png", "#!/bin/sh\nrm -rf /\n")
        assert(exe.status == 415, "a renamed script is refused by its content")
        assert(json.decode(exe.body).code == "upload_type_not_allowed")

        local none = app:handle({ method = "POST", path = "/avatar", query = {}, body = "x=1" })
        assert(none.status == 422 and json.decode(none.body).code == "upload_missing")

        local img = app:handle({ method = "GET", path = "/img", query = {} })
        assert(img.status == 200 and img.headers["Content-Type"] == "image/png")
        assert(img.headers["X-Content-Type-Options"] == "nosniff")
        assert(img.headers["Cache-Control"] == "private, max-age=3600")
        local s = app:handle({ method = "GET", path = "/img", query = { kind = "svg" } })
        assert(s.status == 404, "SVG is never served inline")
    "##;
    rt.eval_source(script, "@upload").await.unwrap();
}
